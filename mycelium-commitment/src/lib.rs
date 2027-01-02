//! # mycelium-commitment — the contract net, as five records
//!
//! The v3 contracts axis (`docs/plans/v3-contracts-axis.md` §6.9, §13.2) names the third of the
//! epoch's three coordination models — beside the tuple space's competitive `take` and the
//! blackboard's shared facts — and insists it is **a composition, not a subsystem**:
//!
//! > A commitment links a declared requirement, an authorized participant's acceptance, the relevant
//! > mandate and resource allocation, and the receipts and assessments that accumulate afterwards
//! > establishing what happened.
//!
//! This crate is that composition with a mechanism per record, and nothing the substrate does not
//! already have:
//!
//! | Record | Mechanism | Where it lives |
//! |---|---|---|
//! | **announce** — a declared requirement with terms, deadline, criteria; signed when the declarer holds a key | a KV head, declarer-owned | `cn/{requirement}` |
//! | **offer** — a participant's willingness; *not yet an obligation*; signed when the participant holds a key | `append` on a log stream | `log/cn/{requirement}/offers` |
//! | **award** — acceptance: one participant, one requirement, once | the deterministic lowest-participant rule (the tuple-space primary election's rule), written with **`set_with_receipt`** | `cn/{requirement}/award` |
//! | **report** — the awardee's receipt of the work: outcome, or *unknown*; signed | `append` | `log/cn/{requirement}/reports` |
//! | **assess** — whether the requirement was satisfied; signed | `append` | `log/cn/{requirement}/assessments` |
//!
//! All six records — a close is the sixth — are signed in Mycelium's signing envelope ([`mycelium::sig`],
//! `docs/reference/signatures.md`), each as its own kind of record in the node's fleet: a signature made for one kind, one
//! record or one fleet is refused as any other. **Signing and checking need a node with a `[tls]` identity**, whose CA
//! certificate says which fleet it is of; on one without, both answer [`CommitmentRefusal::NoFleet`].
//!
//! ## The rules, in the plan's words
//!
//! - **No component assigns another participant's obligation.** An award only records an *offer* the
//!   participant made; a requirement with no offers is a visible state ([`CommitmentRefusal::NoOffers`]),
//!   not a retry loop.
//!
//!   **And the rule now has a mechanism under it.** It used to be a convention: an offer names its
//!   participant in a field, so any member able to append to the stream could post an offer naming
//!   somebody else, and the deterministic rule would award that participant work they never offered
//!   — with every reader checking the award against the offers agreeing it was correct. An offer is
//!   signed when the participant holds a key ([`ContractNet::offer_signed`]), and a declarer that
//!   cares awards from [`offers_verified`](ContractNet::offers_verified), where a forgery is not a
//!   candidate. An award is signed by its declarer the same way ([`Award::signed`]).
//!
//!   **Unsigned stays legal and keeps meaning *unproven*.** A single-tenant mesh whose members are
//!   trusted equally has nothing to prove to itself, and [`plan_award`](ContractNet::plan_award)
//!   takes it. What is not legal is reading an unsigned record as proof:
//!   [`verify_offer`] and [`verify_award`] answer `false` for one, never true-by-absence.
//!
//!   **What a verifying signature does and does not establish** — the same care item 1 takes with a
//!   receipt. It proves the holder of that key made the record, as this kind of record and in this fleet. Whether the key belongs to the
//!   participant the record names is `sys/identity/{node}`'s question, and that is only as strong as
//!   `require_identity_proofs`, which is **on by default** since the substrate's post-360 plan row S:
//!   with proofs explicitly off an admitted node can append its own key to another node's identity
//!   entry (`src/consensus.rs`, and why identity-auth Phase 2 exists), and first sighting of a node is
//!   trust on first use either way. So this is `SelfImposedPrevention` in the guardrails tier
//!   vocabulary, and it rises no higher on its own. Where the participant is not a node at all —
//!   a principal, a driver, a service — the key directory is the caller's, which is why
//!   `offers_verified` takes a resolver rather than reaching into the mesh.
//! - **One award per requirement.** A second award is **refused** ([`CommitmentRefusal::AlreadyAwarded`]),
//!   never written over the first. Two declarers racing to the same key is the companion's defining
//!   failure and gets a replay witness in CN2; here the refusal is the local half of that rule.
//! - **The award is a receipt-bearing operation, never a KV write alone.** [`Awarded`] carries the
//!   `WriteReceipt` item 1 returns, under `operation_id = cn/{requirement}/award`, so a retry of the
//!   award is recognisable and its durability is what the receipt says, no more.
//! - **An awarded participant that vanishes leaves an award with no report** — reported as such by
//!   whoever reads the streams; re-announcement is the declarer's decision under its own policy, never
//!   automatic reassignment by this crate.
//! - **The declarer is not the only permitted assessor.** Anyone may assess; an assessment names its
//!   assessor and is signed when the assessor holds a key — **unsigned means unproven**, and
//!   [`verify_assessment`] says `false` for it rather than true-by-absence. The same rule holds for all six records.
//!
//! ## Every record answers one announcement
//!
//! An offer, a close, an award, a report and an assessment carry the digest of the announcement they answer
//! ([`Announcement::sha256`]): its declarer, terms, criteria, deadline and time. **An offer is a promise about one text**, so a
//! changed announcement is another one, and the offers made on the earlier one do not count for it, signed or not. On the plain
//! path that keeps two announcements of one name apart; on the checked path, where the announcement is signed too, it is also why
//! a member who rewrites the terms gains nothing: what was signed says which text it was about.
//!
//! **Hold the announcement you act on.** The head `cn/{requirement}` is one key any member can overwrite, so the checked
//! readers take the announcement the caller holds and never read the head again: writing over the head hides no award. (The award has
//! a key of its own, and that one can be written over too: see below.) A
//! participant gets one with [`ContractNet::announcement_of_verified`], under the key of the declarer it names. Offering and
//! closing, which are about the present, do compare, and refuse with [`CommitmentRefusal::HeadDiffers`].
//!
//! **What a declarer keeps over a restart:** the [`Announcement`] that `announce` returned, the [`Close`] that `close` did, and the
//! [`Award`] in what `commit_award` returned. Put them back with [`ContractNet::announce_again`], [`ContractNet::reassert_close`] and
//! [`ContractNet::award_again`]; none decides anything new. `announce` with the very same terms, criteria and deadline returns the
//! announcement that stands, so a restart that announces them again loses no offer. A deadline computed anew is another deadline, and so another
//! announcement; after an award, that is a second job. Before you announce something else under the name, put the last one back
//! (`announce_again`): the new one is then dated after it, whatever the clock says.
//!
//! **Where work must not be done twice, award linearizably** ([`ContractNet::commit_award_linearizable_verified`]). On the plain path one
//! award for one announcement is the declarer's own promise, kept by what it holds: a handle that committed an award, or was given it
//! back, refuses to choose again whatever stands in the store. A declarer that restarts without its award can be led to give the work
//! twice. The consensus slot is decided once for the fleet and needs no memory.
//!
//! **When a declarer's key changes**, the caller's directory says what still counts. It may give several keys for a name (`resolve`
//! returns an `Option` or a `Vec`): beside the new key, one that was *replaced* keeps its records standing, as
//! [`past_identity_keys`](mycelium::GossipAgent::past_identity_keys) does for a node's. One that was *stolen* is left out, and nothing it
//! signed counts. The declarer then signs the same announcement, close and award again, with `signed`, and puts them back as above. What
//! names a record leaves its signature out, so every offer still answers. (Announcing the same words under the new key makes another
//! announcement instead.) **A replaced key keeps all its power while the directory gives it**, for new records too, and nothing here ends
//! that: leave out one that may have leaked. An award in the consensus slot cannot be replaced: that name
//! is spent.
//!
//! Heads and terms are in the gossip KV; offers, reports and assessments are the companion's streams
//! under one prefix (`cn/`, registered in `mycelium`'s namespace table). Time enters through the
//! caller (`now_ms`), so every decision here is pure in time and a harness can drive it.
//!
//! ## Which offers were in time: the declarer's close (post-360 row H)
//!
//! **No timestamp an offerer can write decides whether its offer was late.** `offered_at_ms` is a
//! field the offerer writes; so is the HLC segment of an offer's log key (`log/cn/{r}/offers/{hlc}/…`
//! is a KV key any member can `set` with any number in it — #609's review backdated one to
//! `0000000000010000` and won an award a minute after the deadline). So the deadline is not judged
//! on either. The **declarer closes** the requirement ([`ContractNet::close`]) — at or after
//! `deadline_ms` on its own clock (the `now_ms` it passes) — appending a [`Close`] to the
//! requirement's close stream `cn/{requirement}/closes` that names every offer the declarer's node holds
//! at that moment, each by its log position and the SHA-256 of its encoding, and binds the announcement
//! it closes (its deadline and digest). An award counts **only offers the close names**, and is refused
//! ([`CommitmentRefusal::NotClosed`]) before a close exists. An offer that reaches the stream after the
//! close is not a candidate whatever its key or stamp says.
//!
//! **Which close counts.** A stream rather than one key, so a forged close cannot pre-empt the
//! declarer's and an overwrite cannot erase it for good (#609's review, round 2). The checked path
//! ([`ContractNet::close_of_verified`], [`ContractNet::plan_award_verified`]) takes the **earliest close
//! that verifies under the declarer the caller pins** — earliest by the close's own signed
//! `closed_at_ms`, tie-broken by its digest, never by stream key (round 3: any member writes keys, and a
//! genuine close copied to a backdated key changes nothing). Forged entries are passed over. **Recovery
//! re-asserts; it never re-decides** (round 3): if the declarer's close is overwritten, `close` re-appends
//! the close that handle made, byte for byte, and a restarted declarer re-asserts the close it kept with
//! [`ContractNet::reassert_close`] — a re-close never admits an offer the first close did not. A
//! declarer that genuinely signs two different closes has equivocated: the earlier-dated counts, and both
//! sit on the stream. The unverified path ([`ContractNet::close_of`]) takes the earliest close (the same
//! order) that names the announcement's declarer, deadline and digest and is dated at or after the
//! deadline — **a forged unsigned close dated at or after the deadline still steers it**; any member can
//! append one, so that path is steerable, as its docs say. A close is refused by name before it would
//! exceed one KV write ([`MAX_CLOSE_WRITE_BYTES`]) and read back after its append.
//!
//! **The checked path can still be steered by deletion** (#609's review, round 3): a close names offers by
//! log position and hash, and the award re-reads them from the stream — so a member who deletes or
//! rewrites another participant's named, signed offer removes it from the candidates, and the award does
//! not show it (the close and the award's `close_sha256` are untouched). That is not a lateness break —
//! no late offer gets in — but it is a member steering the checked path. **Follow-up, not built:** carry
//! each named offer's signed bytes inside the close and award from that copy.
//!
//! **What a member can still do with every signature checked**, beside that deletion:
//!
//! - **Overwrite or delete the award** at its plain key, and with it the winner's offer. Readers find none until the declarer puts it back
//!   ([`ContractNet::award_again`]). A declarer that kept it never chooses anew; one that restarted without it does, and the work is given
//!   twice.
//! - **Take the consensus slot** `cn/{requirement}/award` first, with a record of its own. The name is then spent on both paths, and each says
//!   so ([`CommitmentRefusal::UnprovenAwardHolds`], [`CommitmentRefusal::AwardNotWritten`]): announce under another.
//!
//! - **Overwrite or delete the head.** Nobody new can then offer or close, and each is told so
//!   ([`CommitmentRefusal::HeadDiffers`]); the declarer puts it back with [`ContractNet::announce_again`]. What was signed
//!   about the genuine text stands.
//! - **Put back an older announcement of the same name**, which the declarer did sign, with the offers and the award made on it. A
//!   caller that holds the newer one refuses it, by `announced_at_ms` ([`ContractNet::announcement_since`]); one that never saw the
//!   newer cannot tell. A name used once has no older one.
//!
//! **The residual, stated:** the declarer decides which offers arrived in time. A signed close establishes **which offers the declarer counted** and that it bound this announcement; it does **not** establish when the declarer closed — `closed_at_ms` is the declarer's own claim, checked against nothing but the deadline it names. A declarer that closes late admits late offers; one
//! that omits an offer excludes it; a signed close makes either attributable to the declarer, not
//! detectable from the record alone. Unsigned, the close is like the announcement head: declarer-owned by
//! convention, writable by any member through the Rust API or a peer (the gateway's KV doors refuse
//! `cn/`). The HLC-contagion question the review raised (one fast member pulling every node's HLC
//! forward) does not apply: no HLC decides lateness.
//!
//! An award read back is checked too: [`ContractNet::award_of`] reports only a record that names its
//! requirement and operation, and [`ContractNet::award_of_verified`] only one the declarer **the caller
//! names** signed for the announcement the caller holds. Offers, reports and assessments are read only when they name the requirement whose
//! stream holds them.

#![deny(unsafe_code)]

use bytes::Bytes;
use mycelium::mandate::{Mandate, MandateRefusal, ResourceAuthority};
use mycelium::sig::{self, domain, FleetId, PublicKey, SecretKey, Signature};
use mycelium::{CommitError, CommitReceipt, ConsensusConfig, GossipAgent, OperationId, ReceiptError, WriteReceipt};
use serde::{Deserialize, Serialize};
use std::sync::Arc;

/// The companion's KV prefix — the same string as `mycelium::signal::kv_ns::CN`.
pub const CN_PREFIX: &str = "cn/";

fn head_key(requirement: &str) -> String {
    format!("{CN_PREFIX}{requirement}")
}
fn award_key(requirement: &str) -> String {
    format!("{CN_PREFIX}{requirement}/award")
}
fn closes_stream(requirement: &str) -> String {
    format!("cn/{requirement}/closes")
}

/// The most a single KV write may carry, key and value together: `mycelium_core::framing::MAX_KV_WRITE_BYTES`
/// (10 MiB less 64 KiB), which the public API does not re-export. A close is refused by name before it
/// would pass this, and every close is read back after its append — the read-back, not this copy, is what
/// proves the write, so a drift between the two is caught as `CloseNotWritten` rather than reported as `Ok`.
pub const MAX_CLOSE_WRITE_BYTES: usize = 10 * 1024 * 1024 - 64 * 1024;

fn sha256_hex(bytes: &[u8]) -> String {
    use sha2::{Digest, Sha256};
    Sha256::digest(bytes).iter().map(|b| format!("{b:02x}")).collect()
}
fn offers_stream(requirement: &str) -> String {
    format!("cn/{requirement}/offers")
}
fn reports_stream(requirement: &str) -> String {
    format!("cn/{requirement}/reports")
}
fn assessments_stream(requirement: &str) -> String {
    format!("cn/{requirement}/assessments")
}

/// Sign `payload` as a record of `what` in `fleet`. Every signature this crate makes is made here.
fn sign_as(what: &sig::Domain<sig::Fleet>, fleet: FleetId, key: &ed25519_dalek::SigningKey, payload: &[u8]) -> Signature {
    // Its two refusals are a key of another suite, which `SecretKey::ed25519` cannot make, and a backend that Ed25519
    // does not use.
    sig::sign(what, fleet, &SecretKey::ed25519(key), payload).expect("an Ed25519 key signs an Ed25519 domain")
}

/// Is `signature` that of `key` over `payload`, as a record of `what` in `fleet`? Every check this crate makes is made
/// here. `false` for none.
fn holds(what: &sig::Domain<sig::Fleet>, fleet: FleetId, keys: &[PublicKey], payload: &[u8], signature: Option<&Signature>) -> bool {
    signature.is_some_and(|s| sig::verify(what, fleet, keys, payload, s).is_ok())
}

/// The keys a caller's directory gives for one name, read. **More than one is a name whose key was replaced**: what the
/// earlier one signed still counts. An `Option` or a `Vec` of keys will do.
fn read_keys(keys: impl IntoIterator<Item = [u8; 32]>) -> Vec<PublicKey> {
    keys.into_iter().filter_map(|k| read_key(&k)).collect()
}

/// A caller's key in the form the envelope verifies with, or `None` for one that cannot be a key. Reading one costs about
/// as much as verifying a signature, so a reader of many records reads it once.
fn read_key(key: &[u8; 32]) -> Option<PublicKey> {
    PublicKey::from_bytes(sig::Suite::Ed25519, key).ok()
}

/// A declared requirement: desired work, its terms, when offers close, what satisfies it.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct Announcement {
    pub requirement: String,
    pub declarer: String,
    pub terms: String,
    pub criteria: String,
    /// When offers close, on the declarer's clock: the declarer may [`close`](ContractNet::close) the
    /// requirement at or after it, and an award counts only the offers the close names. No stamp an
    /// offerer writes — `offered_at_ms` or its log key's HLC — is compared against it.
    pub deadline_ms: u64,
    /// When the declarer says it announced, on its own clock. Of two announcements of one name, the later is the newer.
    pub announced_at_ms: u64,
    /// The declarer's, as a `commitment/announcement` over [`Announcement::canonical_bytes`]; `None` means unsigned.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub signature: Option<Signature>,
}

impl Announcement {
    /// What a signature covers, as the payload of the signing envelope: the record as JSON, without its signature.
    pub fn canonical_bytes(&self) -> Vec<u8> {
        let unsigned = Announcement { signature: None, ..self.clone() };
        serde_json::to_vec(&unsigned).unwrap_or_default()
    }

    /// Lowercase hex SHA-256 of what the announcement says, its signature left out — what every other record here names it by.
    pub fn sha256(&self) -> String {
        sha256_hex(&self.canonical_bytes())
    }

    /// Sign this announcement as the declarer, in `fleet` ([`ContractNet::fleet_id`]). Consuming, so a signed record is built once and
    /// not mutated afterwards — a mutated one would carry a signature over bytes it no longer has.
    pub fn signed(self, fleet: FleetId, key: &ed25519_dalek::SigningKey) -> Self {
        let signature = Some(sign_as(&domain::COMMITMENT_ANNOUNCEMENT, fleet, key, &self.canonical_bytes()));
        Self { signature, ..self }
    }

    /// Whether the declarer signed at all. `false` means *unproven*, not *forged*.
    pub fn is_signed(&self) -> bool {
        self.signature.is_some()
    }

    /// Whether this says the same as a new announcement would, but for when it was made.
    fn same_terms(&self, other: &Announcement) -> bool {
        (&self.requirement, &self.declarer, &self.terms, &self.criteria, self.deadline_ms)
            == (&other.requirement, &other.declarer, &other.terms, &other.criteria, other.deadline_ms)
    }
}

/// Verify an announcement against the **declarer's** Ed25519 public key, in the reader's own `fleet`. `false` for an unsigned one.
pub fn verify_announcement(announcement: &Announcement, fleet: FleetId, key: &[u8; 32]) -> bool {
    read_key(key).is_some_and(|key| holds(&domain::COMMITMENT_ANNOUNCEMENT, fleet, &[key], &announcement.canonical_bytes(), announcement.signature.as_ref()))
}

/// A participant's willingness to undertake a requirement. Not yet an obligation.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct Offer {
    pub requirement: String,
    /// [`Announcement::sha256`] of the announcement this answers.
    pub announcement_sha256: String,
    pub participant: String,
    pub bid: String,
    /// The offerer's own stamp — part of the signed record, **not** what decides lateness (the
    /// declarer's [`Close`] does; see the crate doc).
    pub offered_at_ms: u64,
    /// The participant's, as a `commitment/offer` over [`Offer::canonical_bytes`]; `None` means unsigned.
    ///
    /// **Why an offer is the record that most needs one.** The crate's first rule is that *no
    /// component assigns another participant's obligation* — and an unsigned offer defeats exactly
    /// that, because any member who can append to the stream can post an offer naming somebody
    /// else as `participant`, and [`AwardRule::LowestParticipant`] will duly award them work they
    /// never offered to do. A signature is what turns that rule from a convention into something a
    /// declarer can check ([`ContractNet::offers_verified`]).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub signature: Option<Signature>,
}

impl Offer {
    /// What a signature covers, as the payload of the signing envelope: the record as JSON, without its signature.
    pub fn canonical_bytes(&self) -> Vec<u8> {
        let unsigned = Offer { signature: None, ..self.clone() };
        serde_json::to_vec(&unsigned).unwrap_or_default()
    }

    /// Sign this offer as the participant, in `fleet` ([`ContractNet::fleet_id`]). Consuming, so a signed record is built once and
    /// not mutated afterwards — a mutated one would carry a signature over bytes it no longer has.
    pub fn signed(self, fleet: FleetId, key: &ed25519_dalek::SigningKey) -> Self {
        let signature = Some(sign_as(&domain::COMMITMENT_OFFER, fleet, key, &self.canonical_bytes()));
        Self { signature, ..self }
    }

    /// Whether the participant signed at all. `false` means *unproven*, not *forged*.
    pub fn is_signed(&self) -> bool {
        self.signature.is_some()
    }
}

/// Verify an offer against the **participant's** Ed25519 public key, in the reader's own `fleet`. `false` for an unsigned one,
/// and `false` for one signed by anybody else — which is the whole point: the key belongs to the
/// participant the offer names, so a forgery fails even when it is validly signed by its forger.
pub fn verify_offer(offer: &Offer, fleet: FleetId, key: &[u8; 32]) -> bool {
    read_key(key).is_some_and(|key| holds(&domain::COMMITMENT_OFFER, fleet, &[key], &offer.canonical_bytes(), offer.signature.as_ref()))
}

/// One offer as a [`Close`] names it: its log position and the SHA-256 of its encoding, so a copy of
/// the record at another position, or another record at this position, is not the offer named.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct ClosedOffer {
    pub hlc: u64,
    /// Lowercase hex SHA-256 of the offer's encoding (`serde_json`, signature included).
    pub sha256: String,
}

impl ClosedOffer {
    /// How a close names the offer at `hlc`.
    pub fn of(hlc: u64, offer: &Offer) -> Self {
        Self { hlc, sha256: sha256_hex(&encode(offer)) }
    }
}

/// The declarer's close: **which offers arrived in time**, in the declarer's own words (post-360 row H).
/// Appended to the requirement's close stream `cn/{requirement}/closes` at or after the deadline on the
/// declarer's clock; an award counts only the offers it names. It binds the announcement it closes —
/// its deadline and its digest — so a close made for one announcement is not a close of another under
/// the same name. See the crate doc for what this does and does not establish.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct Close {
    pub requirement: String,
    pub declarer: String,
    /// The deadline of the announcement this closes.
    pub deadline_ms: u64,
    /// [`Announcement::sha256`] of the announcement this closes.
    #[serde(default)]
    pub announcement_sha256: String,
    /// When the declarer says it closed, on its own clock. **The declarer's claim, not a measurement**:
    /// signed with the close, so a declarer that closes "at the deadline" while naming offers that came
    /// later has signed the pair — but nothing here checks `closed_at_ms` against any clock but the
    /// declarer's own.
    pub closed_at_ms: u64,
    /// Every offer the declarer's node held when it closed.
    pub offers: Vec<ClosedOffer>,
    /// The declarer's, as a `commitment/close` over [`Close::canonical_bytes`]; `None` means unsigned.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub signature: Option<Signature>,
}

impl Close {
    /// What a signature covers, as the payload of the signing envelope: the record as JSON, without its signature.
    pub fn canonical_bytes(&self) -> Vec<u8> {
        let unsigned = Close { signature: None, ..self.clone() };
        serde_json::to_vec(&unsigned).unwrap_or_default()
    }

    /// Sign this close as the declarer, in `fleet` ([`ContractNet::fleet_id`]). Consuming, so a signed record is built once and
    /// not mutated afterwards — a mutated one would carry a signature over bytes it no longer has.
    pub fn signed(self, fleet: FleetId, key: &ed25519_dalek::SigningKey) -> Self {
        let signature = Some(sign_as(&domain::COMMITMENT_CLOSE, fleet, key, &self.canonical_bytes()));
        Self { signature, ..self }
    }

    /// Whether the declarer signed at all. `false` means *unproven*, not *forged*.
    pub fn is_signed(&self) -> bool {
        self.signature.is_some()
    }

    /// Whether this close names the offer at `hlc`.
    pub fn names(&self, hlc: u64, offer: &Offer) -> bool {
        let named = ClosedOffer::of(hlc, offer);
        self.offers.contains(&named)
    }

    /// Lowercase hex SHA-256 of the close's encoding, signature included — what an [`Award`] records as
    /// the close it was chosen from.
    pub fn sha256(&self) -> String {
        sha256_hex(&encode(self))
    }

    /// Whether this is a close of `announcement` by its declarer, at or after its deadline — the checks
    /// both paths make before any signature.
    pub fn closes(&self, announcement: &Announcement) -> bool {
        self.requirement == announcement.requirement
            && self.declarer == announcement.declarer
            && self.deadline_ms == announcement.deadline_ms
            && self.announcement_sha256 == announcement.sha256()
            && self.closed_at_ms >= announcement.deadline_ms
    }
}

/// Verify a close against the **declarer's** Ed25519 public key, in the reader's own `fleet`. `false` for an unsigned one.
pub fn verify_close(close: &Close, fleet: FleetId, key: &[u8; 32]) -> bool {
    read_key(key).is_some_and(|key| holds(&domain::COMMITMENT_CLOSE, fleet, &[key], &close.canonical_bytes(), close.signature.as_ref()))
}

fn announced_by(announcement: &Announcement, (fleet, keys): &(FleetId, Vec<PublicKey>)) -> bool {
    holds(&domain::COMMITMENT_ANNOUNCEMENT, *fleet, keys, &announcement.canonical_bytes(), announcement.signature.as_ref())
}

fn closed_by(close: &Close, (fleet, keys): &(FleetId, Vec<PublicKey>)) -> bool {
    holds(&domain::COMMITMENT_CLOSE, *fleet, keys, &close.canonical_bytes(), close.signature.as_ref())
}

fn awarded_by(award: &Award, declarer: &str, (fleet, keys): &(FleetId, Vec<PublicKey>)) -> bool {
    award.declarer == declarer && holds(&domain::COMMITMENT_AWARD, *fleet, keys, &award.canonical_bytes(), award.signature.as_ref())
}

/// The acceptance: one participant's offer, taken, once.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct Award {
    pub requirement: String,
    /// [`Announcement::sha256`] of the announcement this answers.
    pub announcement_sha256: String,
    pub participant: String,
    pub declarer: String,
    /// The log position of the offer awarded — the award records an offer that was made.
    pub offer_hlc: u64,
    pub awarded_at_ms: u64,
    /// The operation the award was written under: `cn/{requirement}/award`.
    pub operation_id: String,
    /// [`Close::sha256`] of the close the award was chosen from, so an award can be checked against the
    /// offers that close named. Empty on an award planned before closes existed.
    #[serde(default)]
    pub close_sha256: String,
    /// The **declarer's**, as a `commitment/award` over [`Award::canonical_bytes`]; `None` means unsigned.
    ///
    /// An award names a `declarer`, and without a signature that name is a claim rather than a
    /// fact: any member can write `cn/{requirement}/award` and say the announcement's declarer made
    /// it. The signature is what lets a participant check that the acceptance came from the party
    /// that announced the requirement, rather than trusting the key it was written under.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub signature: Option<Signature>,
}

impl Award {
    /// What a signature covers, as the payload of the signing envelope: the record as JSON, without its signature.
    pub fn canonical_bytes(&self) -> Vec<u8> {
        let unsigned = Award { signature: None, ..self.clone() };
        serde_json::to_vec(&unsigned).unwrap_or_default()
    }

    /// Sign this award as the declarer, in `fleet` ([`ContractNet::fleet_id`]). Consuming, so a signed record is built once and
    /// not mutated afterwards — a mutated one would carry a signature over bytes it no longer has.
    pub fn signed(self, fleet: FleetId, key: &ed25519_dalek::SigningKey) -> Self {
        let signature = Some(sign_as(&domain::COMMITMENT_AWARD, fleet, key, &self.canonical_bytes()));
        Self { signature, ..self }
    }

    /// Whether the declarer signed at all. `false` means *unproven*, not *forged*.
    pub fn is_signed(&self) -> bool {
        self.signature.is_some()
    }
}

/// Verify an award against the **declarer's** Ed25519 public key, in the reader's own `fleet`. `false` for an unsigned one.
pub fn verify_award(award: &Award, fleet: FleetId, key: &[u8; 32]) -> bool {
    read_key(key).is_some_and(|key| holds(&domain::COMMITMENT_AWARD, fleet, &[key], &award.canonical_bytes(), award.signature.as_ref()))
}

/// What became of the work, in the receipts vocabulary: an outcome, or *unknown* — never
/// "nothing happened".
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub enum Outcome {
    Fulfilled,
    Failed(String),
    /// The participant cannot say — a timeout, a lost acknowledgement. The honest report.
    Unknown,
}

/// The awardee's report against the award's operation.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct Report {
    pub requirement: String,
    /// [`Announcement::sha256`] of the announcement this is about.
    pub announcement_sha256: String,
    pub participant: String,
    pub outcome: Outcome,
    /// The award's operation id, so a report is tied to *this* acceptance and no other.
    pub operation_id: String,
    pub reported_at_ms: u64,
    /// The participant's, as a `commitment/report` over [`Report::canonical_bytes`]; `None` means unsigned.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub signature: Option<Signature>,
}

impl Report {
    /// What a signature covers, as the payload of the signing envelope: the record as JSON, without its signature.
    pub fn canonical_bytes(&self) -> Vec<u8> {
        let unsigned = Report { signature: None, ..self.clone() };
        serde_json::to_vec(&unsigned).unwrap_or_default()
    }

    /// Sign this report as the participant, in `fleet` ([`ContractNet::fleet_id`]). Consuming, so a signed record is built once and
    /// not mutated afterwards — a mutated one would carry a signature over bytes it no longer has.
    pub fn signed(self, fleet: FleetId, key: &ed25519_dalek::SigningKey) -> Self {
        let signature = Some(sign_as(&domain::COMMITMENT_REPORT, fleet, key, &self.canonical_bytes()));
        Self { signature, ..self }
    }

    /// Whether the participant signed at all. `false` means *unproven*, not *forged*.
    pub fn is_signed(&self) -> bool {
        self.signature.is_some()
    }
}

/// Verify a report against the **participant's** Ed25519 public key, in the reader's own `fleet`. `false` for an unsigned one.
pub fn verify_report(report: &Report, fleet: FleetId, key: &[u8; 32]) -> bool {
    read_key(key).is_some_and(|key| holds(&domain::COMMITMENT_REPORT, fleet, &[key], &report.canonical_bytes(), report.signature.as_ref()))
}

/// Whether the requirement was satisfied, by someone with standing to say — not necessarily the
/// declarer. `signature` is the assessor's, as a `commitment/assessment` over [`Assessment::canonical_bytes`]; `None`
/// means unsigned.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct Assessment {
    pub requirement: String,
    /// [`Announcement::sha256`] of the announcement this is about.
    pub announcement_sha256: String,
    pub assessor: String,
    pub satisfied: bool,
    pub note: String,
    pub assessed_at_ms: u64,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub signature: Option<Signature>,
}

impl Assessment {
    /// What a signature covers, as the payload of the signing envelope: the record as JSON, without its signature.
    pub fn canonical_bytes(&self) -> Vec<u8> {
        let unsigned = Assessment { signature: None, ..self.clone() };
        serde_json::to_vec(&unsigned).unwrap_or_default()
    }

    /// Sign this assessment as the assessor, in `fleet` ([`ContractNet::fleet_id`]). Consuming, so a signed record is built once and
    /// not mutated afterwards — a mutated one would carry a signature over bytes it no longer has.
    pub fn signed(self, fleet: FleetId, key: &ed25519_dalek::SigningKey) -> Self {
        let signature = Some(sign_as(&domain::COMMITMENT_ASSESSMENT, fleet, key, &self.canonical_bytes()));
        Self { signature, ..self }
    }

    /// Whether the assessor signed at all. `false` means *unproven*, not *forged*.
    pub fn is_signed(&self) -> bool {
        self.signature.is_some()
    }
}

/// Verify an assessment against the assessor's Ed25519 public key, in the reader's own `fleet`. `false` for an unsigned one.
pub fn verify_assessment(assessment: &Assessment, fleet: FleetId, key: &[u8; 32]) -> bool {
    read_key(key).is_some_and(|key| holds(&domain::COMMITMENT_ASSESSMENT, fleet, &[key], &assessment.canonical_bytes(), assessment.signature.as_ref()))
}

/// An award that was written, with the receipt that says what the write established.
#[derive(Clone, Debug)]
pub struct Awarded {
    pub award: Award,
    pub receipt: WriteReceipt,
}

/// An award committed through a consensus round (CN2), with item 1's commit receipt: the cluster
/// agreed, and `commit.local_durability` says whether *this* node has it on disk — two statements. On what the first
/// rests is at [`commit_award_linearizable`](ContractNet::commit_award_linearizable).
#[derive(Clone, Debug)]
pub struct AwardedLinearizable {
    pub award: Award,
    pub commit: CommitReceipt,
}

/// Why an award was not made. **Each is a visible state, not a retry.**
///
/// `#[non_exhaustive]` since the release that boxed [`CommitmentRefusal::AlreadyAwarded`]: the
/// vocabulary of *why an award did not happen* has grown twice already (the mandate refusals at
/// CN3), and one announced break is better than a series of unannounced ones. A `_` arm is required
/// downstream and **must fail closed** — an unrecognised refusal is *no award was made*, never *an
/// award was made*.
#[derive(Debug)]
#[non_exhaustive]
pub enum CommitmentRefusal {
    /// No announcement head exists for the requirement.
    NotAnnounced,
    /// The requirement was announced and nobody offered before its deadline.
    NoOffers,
    /// The requirement already has an award; it is returned, never overwritten.
    ///
    /// **Boxed** since the signature field: an `Award` carries six owned fields and a signature,
    /// and an unboxed one in the error variant makes every `Result` in this crate as large as its
    /// rarest outcome. The box costs an allocation on a path that has already lost a race.
    AlreadyAwarded(Box<Award>),
    /// The award's write did not yield a receipt (item 1's vocabulary: the fate may be unknown).
    Receipt(ReceiptError),
    /// A linearizable award's round produced no commit before its deadline: the award **may or may
    /// not** have committed elsewhere. Not "no award" — a retry resolves it as `AlreadyAwarded` or
    /// as a fresh commit.
    AwardUnknown { ballots_tried: u32 },
    /// A linearizable award's round was refused for a reason other than an existing award.
    NotCommitted(String),
    /// The acceptor's mandate did not authorize the acceptance (CN3): a stale holder's award is
    /// `Superseded { installed, presented }` — the resource has moved to a later epoch than the
    /// one this mandate was minted under. Refused **before** any write.
    Mandate(MandateRefusal),
    /// The mandate presented is not the acceptor's own: it names another holder.
    MandateNotTheAcceptors { holder: String, acceptor: String },
    /// A record in the medium did not decode.
    Encoding(String),
    /// The requirement has no [`Close`]: the declarer has not said which offers arrived in time, so
    /// nothing can be awarded yet (post-360 row H).
    NotClosed,
    /// The verified path found a close that the declarer it was told to trust did not sign.
    CloseUnproven,
    /// Only the announcement's declarer closes a requirement.
    NotTheDeclarer { declarer: String, me: String },
    /// A close before the deadline, on the declarer's clock.
    BeforeDeadline { deadline_ms: u64, now_ms: u64 },
    /// The requirement is already closed — a close this declarer would itself select exists **in this
    /// node's view** (a local read: two of the declarer's nodes closing at once both write, and every
    /// reader selects the earlier). The close is returned.
    AlreadyClosed(Box<Close>),
    /// The close would not fit one KV write ([`MAX_CLOSE_WRITE_BYTES`]): refused before anything is
    /// written. A requirement with that many offers needs compacting or a narrower market.
    CloseTooLarge { bytes: usize, max: usize },
    /// The close was appended but is not in this node's store when read back: not written.
    CloseNotWritten,
    /// [`ContractNet::reassert_close`] was given a close that does not close the current announcement
    /// (another requirement, deadline or announcement digest, or dated before the deadline).
    CloseNotForThisAnnouncement,
    /// The award slot holds a record that decodes as an award **for another requirement or
    /// operation** — somebody else's, not this requirement's award.
    SlotHoldsAnotherRecord { requirement: String, operation_id: String },
    /// The head `cn/{requirement}` is not the announcement you hold: `head` is what stands there, `None` for nothing. `older` when it
    /// was announced before yours. If it is yours, put it back with [`ContractNet::announce_again`]; if you are a participant, read
    /// the head again ([`ContractNet::announcement_of_verified`]) and judge its terms anew.
    HeadDiffers { head: Option<Box<Announcement>>, older: bool },
    /// The announcement given is not signed by the declarer the caller names, or by the key given.
    AnnouncementUnproven,
    /// A requirement's name is empty or has a `/` in it: `r/award` is where the award of `r` lies.
    Name(String),
    /// The award given to commit is not signed by the declarer the caller names. A linearizable slot is decided once, so an award nobody
    /// can prove would spend the name.
    AwardUnproven,
    /// The award given to commit is not one of the announcement the caller holds.
    AwardNotForThisAnnouncement,
    /// The award was not written, or is not what a reader finds. A consensus slot is read before the plain key, and `standing` is the
    /// award in it; `None` when nothing or something else stands.
    AwardNotWritten { standing: Option<Box<Award>> },
    /// The announcement was written and is not in this node's store when read back: refused by the store, or another write won.
    AnnouncementNotWritten,
    /// The award slot holds an award made on another announcement of this requirement. A slot is decided once: a changed announcement
    /// that is to be awarded linearizably needs a name of its own.
    AwardAnswersAnotherAnnouncement(Box<Award>),
    /// This node has no `[tls]` identity, so it is of no fleet: it can neither sign a record nor check one. Nothing was
    /// written. Records without a signature need none.
    NoFleet,
    /// The award slot holds an award the declarer the caller trusts did not sign: the slot is taken
    /// and nothing proves by whom. A linearizable slot stays taken — visible, not repairable here.
    UnprovenAwardHolds(Box<Award>),
}

impl std::fmt::Display for CommitmentRefusal {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            Self::NotAnnounced => f.write_str("the requirement was never announced"),
            Self::NoOffers => f.write_str("nobody offered before the deadline — a visible state, not a retry"),
            Self::AlreadyAwarded(a) => write!(f, "already awarded to {} (offer at hlc {})", a.participant, a.offer_hlc),
            Self::Receipt(e) => write!(f, "the award's write returned no receipt: {e:?}"),
            Self::AwardUnknown { ballots_tried } => write!(
                f,
                "the award's round reached no commit after {ballots_tried} ballot(s) — it may or may not have committed; retry"
            ),
            Self::NotCommitted(e) => write!(f, "the award's round was refused: {e}"),
            Self::Mandate(e) => write!(f, "the acceptor's mandate does not authorize the acceptance: {e}"),
            Self::MandateNotTheAcceptors { holder, acceptor } => {
                write!(f, "the mandate names {holder} as holder, but the acceptor is {acceptor}")
            }
            Self::Encoding(e) => write!(f, "a record did not decode: {e}"),
            Self::NotClosed => f.write_str("the declarer has not closed the requirement — no award before the close"),
            Self::CloseUnproven => f.write_str("the close is not signed by the declarer the caller trusts"),
            Self::NotTheDeclarer { declarer, me } => write!(f, "only the declarer {declarer} closes the requirement, not {me}"),
            Self::BeforeDeadline { deadline_ms, now_ms } => {
                write!(f, "the deadline is {deadline_ms} ms and the declarer's clock reads {now_ms} ms — too early to close")
            }
            Self::AlreadyClosed(c) => write!(f, "already closed at {} ms naming {} offer(s)", c.closed_at_ms, c.offers.len()),
            Self::CloseTooLarge { bytes, max } => write!(f, "the close is too large: {bytes} bytes, one KV write carries at most {max}"),
            Self::CloseNotWritten => f.write_str("the close was not in the store when read back — not written"),
            Self::CloseNotForThisAnnouncement => f.write_str("that close does not close the current announcement"),
            Self::SlotHoldsAnotherRecord { requirement, operation_id } => write!(
                f,
                "the award slot holds a record for requirement {requirement:?} (operation {operation_id:?}), not this one's award"
            ),
            Self::HeadDiffers { head: None, .. } => f.write_str("the head differs from the announcement you hold: nothing stands there"),
            Self::HeadDiffers { head: Some(h), older } => write!(
                f,
                "the head differs from the announcement you hold: {} one by {} stands there, announced at {} ms",
                if *older { "an older" } else { "another" }, h.declarer, h.announced_at_ms
            ),
            Self::AnnouncementUnproven => f.write_str("the announcement is not signed by the declarer the caller trusts"),
            Self::Name(n) => write!(f, "{n:?} is not a name for a requirement: it is empty or has a '/' in it"),
            Self::AwardUnproven => f.write_str("the award is not signed by the declarer the caller names, so it is not put into the slot"),
            Self::AwardNotForThisAnnouncement => f.write_str("the award is not one of the announcement you hold"),
            Self::AwardNotWritten { standing: Some(a) } => {
                write!(f, "the award is not what a reader finds: one to {} stands there; one in the consensus slot is read first and stays", a.participant)
            }
            Self::AwardNotWritten { standing: None } => f.write_str("the award was not in the store when read back — not written"),
            Self::AnnouncementNotWritten => f.write_str("the announcement was not in the store when read back — not written"),
            Self::AwardAnswersAnotherAnnouncement(a) => write!(
                f,
                "the award slot holds an award to {} made on another announcement of this requirement; announce under a new name",
                a.participant
            ),
            Self::NoFleet => f.write_str(
                "this node has no [tls] identity, so it is of no fleet and can neither sign nor check a record: give it one, or use the unsigned path",
            ),
            Self::UnprovenAwardHolds(a) => write!(
                f,
                "the award slot holds an award to {} naming declarer {} that the trusted declarer did not sign",
                a.participant, a.declarer
            ),
        }
    }
}
impl std::error::Error for CommitmentRefusal {}

/// How an award is chosen among the offers made before the deadline.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum AwardRule {
    /// The tuple-space primary election's rule: the lowest participant id wins, ties on the
    /// earlier offer. Deterministic from the offers alone — every reader of the streams reaches
    /// the same conclusion, which is what lets the award be checked rather than trusted.
    LowestParticipant,
}

impl AwardRule {
    /// **Pure** — the offer this rule awards, or `None` when there is nothing to award.
    pub fn choose<'a>(&self, offers: &'a [(u64, Offer)]) -> Option<&'a (u64, Offer)> {
        match self {
            AwardRule::LowestParticipant => {
                offers.iter().min_by(|(ha, a), (hb, b)| a.participant.cmp(&b.participant).then(ha.cmp(hb)))
            }
        }
    }
}

/// The contract net, from one participant's point of view: a handle over the public KV API.
///
/// **A declarer makes one, and clones it** where it needs more: the clones share what it decided, and a second `new` knows nothing of the
/// first's closes and awards, as after a restart.
///
/// `me` is this participant's name in the records — a node, a principal, a driver; the companion
/// does not mint identity and does not check it (item 7's caller context and item 5's mandates are
/// where authority lives; CN3 checks the award against a mandate epoch where one exists).
#[derive(Clone)]
pub struct ContractNet {
    agent: Arc<GossipAgent>,
    me: String,
    /// What this handle decided as a declarer (shared by its clones; lock-order row 59). In memory only: a declarer that restarts
    /// puts back what it kept.
    minted: Arc<std::sync::Mutex<Minted>>,
}

/// What a declarer decided, so that it never decides again because a member hid it.
#[derive(Default)]
struct Minted {
    /// When it last announced each name.
    announced: std::collections::HashMap<String, u64>,
    /// Its closes, by requirement: what [`ContractNet::close`] re-asserts when its own is no longer on the stream.
    closes: std::collections::HashMap<String, Close>,
    /// Its awards, by the digest of the announcement they answer: what a plan refuses to choose anew beside.
    awards: std::collections::HashMap<String, Award>,
}

impl ContractNet {
    pub fn new(agent: Arc<GossipAgent>, me: impl Into<String>) -> Self {
        Self { agent, me: me.into(), minted: Arc::default() }
    }

    fn remembered_close(&self, requirement: &str) -> Option<Close> {
        self.minted().closes.get(requirement).cloned()
    }

    fn remember_close(&self, close: &Close) {
        self.minted().closes.insert(close.requirement.clone(), close.clone());
    }

    fn minted(&self) -> std::sync::MutexGuard<'_, Minted> {
        self.minted.lock().unwrap_or_else(std::sync::PoisonError::into_inner)
    }

    /// Is an award of `sha256`'s announcement this declarer's already, whatever stands in the store?
    fn not_awarded(&self, sha256: &str) -> Result<(), CommitmentRefusal> {
        match self.minted().awards.get(sha256) {
            Some(kept) => Err(CommitmentRefusal::AlreadyAwarded(Box::new(kept.clone()))),
            None => Ok(()),
        }
    }

    /// Hold `award` as this declarer's decision on its announcement. Refused when it made another; the same one, signed
    /// anew, takes the first one's place, and without its signature it does not.
    fn decide(&self, award: &Award) -> Result<(), CommitmentRefusal> {
        if award.declarer != self.me {
            return Ok(());
        }
        let mut minted = self.minted();
        if let Some(kept) = minted.awards.get(&award.announcement_sha256)
            && (kept.canonical_bytes() != award.canonical_bytes() || (kept.is_signed() && !award.is_signed()))
        {
            return Err(CommitmentRefusal::AlreadyAwarded(Box::new(kept.clone())));
        }
        minted.awards.insert(award.announcement_sha256.clone(), award.clone());
        Ok(())
    }

    /// The fleet this node is of, which every signature here is made and checked in: its CA certificate says it.
    /// [`CommitmentRefusal::NoFleet`] without a `[tls]` identity, and before the node has started.
    pub fn fleet_id(&self) -> Result<FleetId, CommitmentRefusal> {
        self.agent.fleet_id().ok_or(CommitmentRefusal::NoFleet)
    }

    /// Who this handle acts as.
    pub fn me(&self) -> &str {
        &self.me
    }

    /// **Announce** a requirement: the head `cn/{requirement}`, declarer-owned, unsigned.
    /// [`announce_signed`](Self::announce_signed) says what comes back and what to keep.
    pub fn announce(
        &self,
        requirement: impl Into<String>,
        terms: impl Into<String>,
        criteria: impl Into<String>,
        deadline_ms: u64,
        now_ms: u64,
    ) -> Result<Announcement, CommitmentRefusal> {
        self.announce_signed(requirement, terms, criteria, deadline_ms, None, now_ms)
    }

    /// **Announce, signed**, which the checked path needs. **Keep what this returns**: it is what
    /// [`close`](Self::close) and the checked readers take, and what [`announce_again`](Self::announce_again) puts back.
    ///
    /// When this declarer's announcement with the same terms, criteria and deadline already stands — signed by `key`, if one is
    /// given — that one is returned and nothing is written, so a declarer that starts again and announces the same keeps its
    /// offers. Anything else is **another announcement**, and the offers made on the earlier one do not count for it. If the earlier one
    /// was awarded, a second award is a second job: use another name, unless you mean that.
    ///
    /// `announced_at_ms` is `now_ms`, or one past this declarer's last announcement of the name where the clock says less, so that
    /// whoever holds the last one follows. A name is not empty and has no `/` ([`CommitmentRefusal::Name`]).
    pub fn announce_signed(
        &self,
        requirement: impl Into<String>,
        terms: impl Into<String>,
        criteria: impl Into<String>,
        deadline_ms: u64,
        key: Option<&ed25519_dalek::SigningKey>,
        now_ms: u64,
    ) -> Result<Announcement, CommitmentRefusal> {
        let signer = self.signer(key)?;
        let requirement = named(requirement.into())?;
        let mut a = Announcement {
            requirement,
            declarer: self.me.clone(),
            terms: terms.into(),
            criteria: criteria.into(),
            deadline_ms,
            announced_at_ms: now_ms,
            signature: None,
        };
        let mine = |standing: &Announcement| signer.is_none_or(|(fleet, k)| announced_by(standing, &(fleet, vec![SecretKey::ed25519(k).public().clone()])));
        let standing = self.announcement(&a.requirement).filter(|standing| standing.declarer == self.me && mine(standing));
        if let Some(standing) = standing.as_ref().filter(|standing| standing.same_terms(&a)) {
            return Ok(standing.clone());
        }
        // Later than its last one, whatever this clock says now: a participant follows the later one, by this time. An unsigned one
        // that stands there may be anybody's, and moves nothing.
        let last = standing.filter(|_| signer.is_some()).map(|s| s.announced_at_ms).max(self.minted().announced.get(&a.requirement).copied());
        a.announced_at_ms = now_ms.max(last.map_or(0, |last| last.saturating_add(1)));
        if let Some((fleet, k)) = signer {
            a = a.signed(fleet, k);
        }
        self.write_announcement(&a)?;
        Ok(a)
    }

    /// **Put back an announcement this declarer made and kept**, byte for byte, when another stands in its place or none does: the
    /// offers, the close and the award made on it answer it as before. No write, and `Ok`, when it still stands. It
    /// does not ask whether a newer one of yours stands there: keep the last one.
    pub fn announce_again(&self, kept: &Announcement) -> Result<(), CommitmentRefusal> {
        if kept.declarer != self.me {
            return Err(CommitmentRefusal::NotTheDeclarer { declarer: kept.declarer.clone(), me: self.me.clone() });
        }
        if self.announcement(&kept.requirement).as_ref() == Some(kept) { Ok(()) } else { self.write_announcement(kept) }
    }

    fn write_announcement(&self, a: &Announcement) -> Result<(), CommitmentRefusal> {
        named(a.requirement.clone())?;
        {
            let mut minted = self.minted();
            let last = minted.announced.entry(a.requirement.clone()).or_default();
            *last = a.announced_at_ms.max(*last);
        }
        let _ = self.agent.kv().set(head_key(&a.requirement).as_str(), encode(a));
        // Read back: the store may refuse a write, and a write stamped later wins over it.
        if self.announcement(&a.requirement).as_ref() == Some(a) { Ok(()) } else { Err(CommitmentRefusal::AnnouncementNotWritten) }
    }

    fn signer<'k>(&self, key: Option<&'k ed25519_dalek::SigningKey>) -> Result<Option<(FleetId, &'k ed25519_dalek::SigningKey)>, CommitmentRefusal> {
        key.map(|k| Ok((self.fleet_id()?, k))).transpose()
    }

    /// The announcement head, if any — **unverified**: any member can write it.
    pub fn announcement(&self, requirement: &str) -> Option<Announcement> {
        self.agent.kv().get(&head_key(requirement)).and_then(|b| decode::<Announcement>(&b)).filter(|a| a.requirement == requirement && named(requirement.to_string()).is_ok())
    }

    /// The announcement head, if `declarer` — whom the caller knows to announce this — signed it with the key `resolve` gives. What a
    /// participant reads before it offers, and holds from then on.
    pub fn announcement_of_verified<K: IntoIterator<Item = [u8; 32]>>(
        &self,
        requirement: &str,
        declarer: &str,
        resolve: impl Fn(&str) -> K,
    ) -> Option<Announcement> {
        self.announcement(requirement).filter(|a| self.proven(a, declarer, resolve).is_ok())
    }

    /// **Is the announcement you hold still the one that stands?** It comes back if it is. If the same declarer has signed a later one,
    /// by `announced_at_ms`, that comes back: judge its terms, and hold it instead. Anything else is
    /// [`CommitmentRefusal::HeadDiffers`], an older one the declarer did sign among them: having held the newer is what tells
    /// them apart, so a caller that keeps what this returns never goes back. The one you hold comes back as it stands: signed again, if the
    /// declarer changed its key and did that. **Keep what comes back**; under the new key alone, the old copy proves nothing.
    pub fn announcement_since<K: IntoIterator<Item = [u8; 32]>>(
        &self,
        held: &Announcement,
        resolve: impl Fn(&str) -> K,
    ) -> Result<Announcement, CommitmentRefusal> {
        let differs = match self.head_is(held) {
            Ok(()) => {
                let as_it_stands = self.announcement_of_verified(&held.requirement, &held.declarer, resolve);
                return Ok(as_it_stands.filter(|head| head.sha256() == held.sha256()).unwrap_or_else(|| held.clone()));
            }
            Err(differs) => differs,
        };
        match self.announcement_of_verified(&held.requirement, &held.declarer, resolve) {
            Some(newer) if newer.announced_at_ms > held.announced_at_ms => Ok(newer),
            _ => Err(differs),
        }
    }

    /// Does the head say what `held` says?
    fn head_is(&self, held: &Announcement) -> Result<(), CommitmentRefusal> {
        match self.announcement(&held.requirement) {
            Some(head) if head.sha256() == held.sha256() => Ok(()),
            Some(head) => Err(CommitmentRefusal::HeadDiffers { older: head.announced_at_ms < held.announced_at_ms, head: Some(Box::new(head)) }),
            None => Err(CommitmentRefusal::HeadDiffers { head: None, older: false }),
        }
    }

    /// The declarer the caller names and its key, if it signed `held`. Never the declarer `held` names: the caller may have it from
    /// the head.
    fn proven<K: IntoIterator<Item = [u8; 32]>>(&self, held: &Announcement, declarer: &str, resolve: impl Fn(&str) -> K) -> Result<(FleetId, Vec<PublicKey>), CommitmentRefusal> {
        let fleet = self.fleet_id()?;
        let by = (fleet, read_keys(resolve(declarer)));
        if held.declarer == declarer && announced_by(held, &by) { Ok(by) } else { Err(CommitmentRefusal::AnnouncementUnproven) }
    }

    /// **Offer** against an announced requirement, on the terms that stand now. Returns the offer's log position, or `None`
    /// when the requirement was never announced — an offer needs something to offer against.
    pub fn offer(&self, requirement: &str, bid: impl Into<String>, now_ms: u64) -> Option<u64> {
        self.offer_signed(&self.announcement(requirement)?, bid, None, now_ms).ok()
    }

    /// **Offer, signed** — the same verb with the participant's key, so a declarer can check that
    /// the offer came from the participant it names ([`offers_verified`](Self::offers_verified)).
    ///
    /// `None` for the key is [`offer`](Self::offer) and stays legal: a single-tenant mesh where
    /// every member is trusted equally has nothing to prove to itself. What is *not* legal is
    /// reading an unsigned offer as proof — [`verify_offer`] answers `false` for it rather than
    /// true-by-absence.
    ///
    /// `announcement` is the one whose terms the participant judged, and the only one the offer answers. Read it with
    /// [`announcement_of_verified`](Self::announcement_of_verified).
    ///
    /// Refused, writing nothing, when another now stands ([`CommitmentRefusal::HeadDiffers`]), or when a
    /// key is given on a node of no fleet ([`CommitmentRefusal::NoFleet`]): an offer meant to be signed is not posted
    /// unsigned.
    ///
    /// **What this does and does not establish.** A verifying signature proves the holder of that
    /// key made the offer. Whether the key belongs to the participant it names is
    /// `sys/identity/{node}`'s question, and *that* is only as strong as
    /// `require_identity_proofs` — **on by default** since post-360 row S; with proofs explicitly off
    /// an admitted node can append its own key to another's identity entry. In the guardrails tier
    /// vocabulary this is `SelfImposedPrevention` and rises no higher on its own.
    pub fn offer_signed(
        &self,
        announcement: &Announcement,
        bid: impl Into<String>,
        key: Option<&ed25519_dalek::SigningKey>,
        now_ms: u64,
    ) -> Result<u64, CommitmentRefusal> {
        let signer = self.signer(key)?;
        self.head_is(announcement)?;
        let mut o = Offer {
            requirement: announcement.requirement.clone(),
            announcement_sha256: announcement.sha256(),
            participant: self.me.clone(),
            bid: bid.into(),
            offered_at_ms: now_ms,
            signature: None,
        };
        if let Some((fleet, k)) = signer {
            o = o.signed(fleet, k);
        }
        Ok(self.agent.kv().append(&offers_stream(&o.requirement), encode(&o)))
    }

    /// Every offer on the requirement, with its log position, in log order — only records that name
    /// **this** requirement: a signed offer copied from another requirement's stream is that
    /// requirement's offer, not this one's (#609's review, finding 3). Offers on an earlier announcement of the name are among them:
    /// [`Offer::announcement_sha256`] tells, and no award counts them.
    pub fn offers(&self, requirement: &str) -> Vec<(u64, Offer)> {
        self.agent
            .kv()
            .scan_log(&offers_stream(requirement), 0, u64::MAX)
            .into_iter()
            .filter_map(|e| decode::<Offer>(&e.value).map(|o| (e.hlc, o)))
            .filter(|(_, o)| o.requirement == requirement)
            .collect()
    }

    /// **Close** the requirement: the declarer's statement of which offers arrived in time — every offer
    /// on `announcement` this node holds now, named by log position and digest — appended to `cn/{requirement}/closes`,
    /// binding `announcement`, the one this declarer made and kept, signed with `key` when one is given — which must be the key
    /// that signed the announcement ([`CommitmentRefusal::AnnouncementUnproven`]). Refused when another announcement stands
    /// ([`CommitmentRefusal::HeadDiffers`]): put yours back with [`announce_again`](Self::announce_again) and close. Only its
    /// declarer closes, and only at or after `deadline_ms` on its own clock (`now_ms`).
    ///
    /// **Once — as this declarer reads it.** With a key, it is [`CommitmentRefusal::AlreadyClosed`] only
    /// when a close of the current announcement verifying under that key is visible; without one, only
    /// when the unverified path would already select a close. A forged close written first does not stop
    /// the declarer's first close. `AlreadyClosed` is a local read.
    ///
    /// **Recovery re-asserts; it never re-decides.** If this declarer's close is no longer visible (it was
    /// overwritten), calling `close` again re-appends **the close this handle made, byte for byte** — the
    /// same offers, the same `closed_at_ms` — so a re-close never admits an offer the first did not (#609's
    /// review, round 3). The handle remembers its closes in memory only: **keep the `Close` this returns**,
    /// and after a restart re-assert it with [`reassert_close`](Self::reassert_close). A handle with no
    /// memory of a close (a new one, or after a restart) cannot tell an overwritten close from none, and
    /// `close` then mints a fresh one from what the node holds now — the residual, stated: a declarer that
    /// restarts, does not keep its close, and has it overwritten everywhere, re-decides.
    ///
    /// The close is refused before writing when it would not fit one KV write
    /// ([`CommitmentRefusal::CloseTooLarge`], [`MAX_CLOSE_WRITE_BYTES`]), and read back after the append
    /// ([`CommitmentRefusal::CloseNotWritten`]) — `Ok` means it is in this node's store.
    pub fn close(
        &self,
        announcement: &Announcement,
        key: Option<&ed25519_dalek::SigningKey>,
        now_ms: u64,
    ) -> Result<Close, CommitmentRefusal> {
        let requirement = announcement.requirement.as_str();
        if announcement.declarer != self.me {
            return Err(CommitmentRefusal::NotTheDeclarer { declarer: announcement.declarer.clone(), me: self.me.clone() });
        }
        if now_ms < announcement.deadline_ms {
            return Err(CommitmentRefusal::BeforeDeadline { deadline_ms: announcement.deadline_ms, now_ms });
        }
        let signer = self.signer(key)?;
        let own = signer.map(|(fleet, k)| (fleet, vec![SecretKey::ed25519(k).public().clone()]));
        if own.as_ref().is_some_and(|by| !announced_by(announcement, by)) {
            return Err(CommitmentRefusal::AnnouncementUnproven);
        }
        self.head_is(announcement)?;
        if let Some(existing) = self.select_close(announcement, own.as_ref()) {
            return Err(CommitmentRefusal::AlreadyClosed(Box::new(existing)));
        }
        // Not visible — overwritten, or never made. If this handle made it, re-assert **that** decision, byte
        // for byte: a re-close never names an offer the first close did not (#609's review, round 3).
        if let Some(original) = self.remembered_close(requirement)
            && original.closes(announcement)
        {
            // The same decision, signed as it is asked for now: a first close without a signature, or under an earlier key, is no
            // reason to count again.
            let original = match signer {
                Some((fleet, k)) if own.as_ref().is_some_and(|by| !closed_by(&original, by)) => original.signed(fleet, k),
                _ => original,
            };
            let close = self.append_close(original)?;
            self.remember_close(&close);
            return Ok(close);
        }
        let mut close = Close {
            requirement: requirement.to_string(),
            declarer: self.me.clone(),
            deadline_ms: announcement.deadline_ms,
            announcement_sha256: announcement.sha256(),
            closed_at_ms: now_ms,
            offers: self.offers(requirement).iter()
                .filter(|(_, o)| o.announcement_sha256 == announcement.sha256())
                .map(|(hlc, o)| ClosedOffer::of(*hlc, o)).collect(),
            signature: None,
        };
        if let Some((fleet, k)) = signer {
            close = close.signed(fleet, k);
        }
        let close = self.append_close(close)?;
        self.remember_close(&close);
        Ok(close)
    }

    /// **Re-assert a close this declarer made**, byte for byte — the recovery for a declarer whose close
    /// was overwritten on the stream and which no longer holds it in memory (it restarted): keep the
    /// close [`close`](Self::close) returned, and pass it here with the announcement you kept. Refused unless it is this declarer's
    /// close of that announcement ([`CommitmentRefusal::NotTheDeclarer`],
    /// [`CommitmentRefusal::CloseNotForThisAnnouncement`]); size-checked and read back like a close.
    pub fn reassert_close(&self, announcement: &Announcement, close: &Close) -> Result<Close, CommitmentRefusal> {
        if close.declarer != self.me {
            return Err(CommitmentRefusal::NotTheDeclarer { declarer: close.declarer.clone(), me: self.me.clone() });
        }
        if !close.closes(announcement) {
            return Err(CommitmentRefusal::CloseNotForThisAnnouncement);
        }
        let close = self.append_close(close.clone())?;
        self.remember_close(&close);
        Ok(close)
    }

    /// Append a close's exact encoding to its stream: refused by name when it would not fit one KV write,
    /// read back afterwards.
    fn append_close(&self, close: Close) -> Result<Close, CommitmentRefusal> {
        let requirement = close.requirement.as_str();
        let encoded = encode(&close);
        // The log key the append writes: `log/{stream}/{hlc:016x}/{node}`.
        let key_len = format!("log/{}/", closes_stream(requirement)).len() + 17 + self.agent.node_id().to_string().len();
        if key_len + encoded.len() > MAX_CLOSE_WRITE_BYTES {
            return Err(CommitmentRefusal::CloseTooLarge { bytes: key_len + encoded.len(), max: MAX_CLOSE_WRITE_BYTES });
        }
        let stream = closes_stream(requirement);
        let hlc = self.agent.kv().append(&stream, encoded);
        let written = self
            .agent
            .kv()
            .scan_log(&stream, hlc, hlc.saturating_add(1))
            .iter()
            .any(|e| decode::<Close>(&e.value).as_ref() == Some(&close));
        if !written {
            return Err(CommitmentRefusal::CloseNotWritten);
        }
        Ok(close)
    }

    /// Every close on the requirement's close stream, with its log position, in log order — unchecked.
    pub fn closes(&self, requirement: &str) -> Vec<(u64, Close)> {
        self.agent
            .kv()
            .scan_log(&closes_stream(requirement), 0, u64::MAX)
            .into_iter()
            .filter_map(|e| decode::<Close>(&e.value).map(|c| (e.hlc, c)))
            .filter(|(_, c)| c.requirement == requirement)
            .collect()
    }

    /// The earliest close of `announcement` (by its declarer, at or after its deadline, binding it) —
    /// and, with `by`, signed by that key in that fleet. **Earliest by the close's own `closed_at_ms`**, tie-broken by
    /// its digest — never by stream key, which any member writes (#609's review, round 3): copying a
    /// genuine close to a backdated key changes nothing. A declarer that genuinely signs two different
    /// closes has equivocated; the earlier-dated one counts, and both are on the stream for anyone to see.
    fn select_close(&self, announcement: &Announcement, by: Option<&(FleetId, Vec<PublicKey>)>) -> Option<Close> {
        self.closes(&announcement.requirement)
            .into_iter()
            .map(|(_, c)| c)
            .filter(|c| c.closes(announcement) && by.is_none_or(|by| closed_by(c, by)))
            .min_by(|a, b| a.closed_at_ms.cmp(&b.closed_at_ms).then_with(|| a.sha256().cmp(&b.sha256())))
    }

    /// The close the **unverified** path counts: the earliest (by `closed_at_ms`, then digest) that closes
    /// the current announcement — names its declarer, its deadline and its digest, and is dated at or
    /// after the deadline. Any member can append an unsigned one that passes this read and steers the
    /// award (see the crate doc).
    pub fn close_of(&self, requirement: &str) -> Option<Close> {
        let announcement = self.announcement(requirement)?;
        self.select_close(&announcement, None)
    }

    /// The close the **checked** path counts: the earliest that closes `announcement`, the one the caller holds, and
    /// verifies under the key `resolve` gives for `declarer`, the declarer the caller pins, who must have signed the
    /// announcement too. A forged or overwritten entry is passed over; it cannot pre-empt the declarer's own signed close.
    pub fn close_of_verified<K: IntoIterator<Item = [u8; 32]>>(
        &self,
        announcement: &Announcement,
        declarer: &str,
        resolve: impl Fn(&str) -> K,
    ) -> Option<Close> {
        let by = self.proven(announcement, declarer, resolve).ok()?;
        self.select_close(announcement, Some(&by))
    }

    /// The offers on `announcement`, the one the caller holds, whose signature verifies under the key `resolve` gives for the
    /// participant they name — **the candidate set a declarer that cares about provenance should award from**.
    ///
    /// Empty on a node of no fleet, which can check nothing ([`fleet_id`](Self::fleet_id)).
    ///
    /// An unsigned offer is not a candidate here, and neither is one signed by anybody but the
    /// participant it names. `resolve` returning `None` for a participant drops that participant's
    /// offers: a key we cannot find is not a key we may assume.
    ///
    /// Where the key comes from is deliberately the caller's business, not this crate's — the
    /// substrate publishes node keys at `sys/identity/{node}`, but a participant here may be a
    /// principal, a driver or a service that is not a node at all, and minting identity is not
    /// something a coordination companion should start doing.
    pub fn offers_verified<K: IntoIterator<Item = [u8; 32]>>(
        &self,
        announcement: &Announcement,
        resolve: impl Fn(&str) -> K,
    ) -> Vec<(u64, Offer)> {
        let Ok(fleet) = self.fleet_id() else { return Vec::new() };
        // Each participant's key, resolved and read once however many offers name it.
        let mut keys: std::collections::HashMap<String, Vec<PublicKey>> = std::collections::HashMap::new();
        let answered = announcement.sha256();
        self.offers(&announcement.requirement)
            .into_iter()
            .filter(|(_, o)| o.announcement_sha256 == answered)
            .filter(|(_, o)| {
                let key = keys.entry(o.participant.clone()).or_insert_with(|| read_keys(resolve(&o.participant)));
                holds(&domain::COMMITMENT_OFFER, fleet, key, &o.canonical_bytes(), o.signature.as_ref())
            })
            .collect()
    }

    /// **Plan** an award: read the head, any existing award and the offers made by the deadline,
    /// and choose by `rule` — **no write**. [`award`](Self::award) is this followed by
    /// [`commit_award`](Self::commit_award); they are separate so a harness can interleave two
    /// declarers' steps and show what the plain path cannot promise (CN2's witness).
    pub fn plan_award(&self, requirement: &str, rule: AwardRule, now_ms: u64) -> Result<Award, CommitmentRefusal> {
        let offers = self.offers(requirement);
        self.plan_award_from(requirement, rule, now_ms, offers)
    }

    /// **Plan an award from a candidate set you chose** — the same rule, over offers the caller has
    /// already filtered. This is the seam that makes provenance the declarer's decision rather than
    /// this crate's policy: pass [`offers_verified`](Self::offers_verified) and a forged offer is
    /// not a candidate; pass [`offers`](Self::offers) and every offer is.
    ///
    /// The close and the already-awarded check still apply — they are the requirement's, not the
    /// candidate set's: only offers the declarer's [`Close`] names count, and there is no award before a
    /// close ([`CommitmentRefusal::NotClosed`]).
    ///
    /// **Unverified, stated plainly.** This path reads the close ([`close_of`](Self::close_of): the
    /// earliest naming the announcement's declarer, deadline and digest, dated at or after the deadline)
    /// and any existing award without a signature check, so **any member able to write
    /// `cn/{requirement}/award` or append to `cn/{requirement}/closes` can block or steer an award here** —
    /// a forged award is `AlreadyAwarded` for good. A declarer that holds keys uses [`plan_award_verified`](Self::plan_award_verified).
    pub fn plan_award_from(
        &self,
        requirement: &str,
        rule: AwardRule,
        now_ms: u64,
        candidates: Vec<(u64, Offer)>,
    ) -> Result<Award, CommitmentRefusal> {
        let announcement = self.announcement(requirement).ok_or(CommitmentRefusal::NotAnnounced)?;
        if let Some(existing) = self.award_of(requirement).filter(|a| a.announcement_sha256 == announcement.sha256()) {
            return Err(CommitmentRefusal::AlreadyAwarded(Box::new(existing)));
        }
        self.not_awarded(&announcement.sha256())?;
        let close = self.select_close(&announcement, None).ok_or(CommitmentRefusal::NotClosed)?;
        self.choose_award(&announcement, rule, now_ms, candidates, &close)
    }

    /// **Plan an award on the checked path**, for `announcement`, the one the caller holds; the head is not read. It and the close
    /// must be signed by `declarer` — the declarer
    /// *the caller* pins, not the one the writable head names — the candidates are the offers whose
    /// signature verifies ([`offers_verified`](Self::offers_verified)) and that the close names, and
    /// only an award `declarer` signed ([`award_of_verified`](Self::award_of_verified)) counts as
    /// already made. An unsigned or foreign record at the plain award key does not block it here: the plain commit writes over it. One
    /// in the consensus slot stays, and is read first, so either commit is refused and says what stands
    /// ([`CommitmentRefusal::AwardNotWritten`], [`CommitmentRefusal::UnprovenAwardHolds`]).
    ///
    /// **It never chooses twice for one announcement**: an award this handle committed or was given back
    /// ([`award_again`](Self::award_again)) is [`CommitmentRefusal::AlreadyAwarded`] though a member wrote over it or deleted it. A
    /// declarer that restarted and did not keep its award cannot tell a hidden one from none, and chooses again. So does a second handle:
    /// make one for a declarer, and clone it.
    ///
    /// **Not unsteerable:** a close names offers by log position and hash, and the award re-reads them from the
    /// stream — so a member who deletes or rewrites another participant's named offer removes it from the
    /// candidates, and the award does not show it (the close and `close_sha256` are untouched). Follow-up, not
    /// built: carry each named offer's signed bytes inside the close and award from that copy (crate doc).
    pub fn plan_award_verified<K: IntoIterator<Item = [u8; 32]>>(
        &self,
        announcement: &Announcement,
        rule: AwardRule,
        now_ms: u64,
        declarer: &str,
        resolve: impl Fn(&str) -> K,
    ) -> Result<Award, CommitmentRefusal> {
        let by = self.proven(announcement, declarer, &resolve)?;
        if let Some(existing) = self.award_of_verified(announcement, declarer, &resolve) {
            return Err(CommitmentRefusal::AlreadyAwarded(Box::new(existing)));
        }
        self.not_awarded(&announcement.sha256())?;
        let Some(close) = self.select_close(announcement, Some(&by)) else {
            // Some close exists that the checked path cannot accept, or none does.
            let none = self.closes(&announcement.requirement).is_empty();
            return Err(if none { CommitmentRefusal::NotClosed } else { CommitmentRefusal::CloseUnproven });
        };
        let candidates = self.offers_verified(announcement, &resolve);
        self.choose_award(announcement, rule, now_ms, candidates, &close)
    }

    /// The rule over the candidates the close names.
    fn choose_award(
        &self,
        announcement: &Announcement,
        rule: AwardRule,
        now_ms: u64,
        candidates: Vec<(u64, Offer)>,
        close: &Close,
    ) -> Result<Award, CommitmentRefusal> {
        let (requirement, answered) = (announcement.requirement.as_str(), announcement.sha256());
        let eligible: Vec<(u64, Offer)> = candidates
            .into_iter()
            .filter(|(hlc, o)| o.requirement == requirement && o.announcement_sha256 == answered && close.names(*hlc, o))
            .collect();
        let (offer_hlc, offer) = rule.choose(&eligible).cloned().ok_or(CommitmentRefusal::NoOffers)?;
        Ok(Award {
            requirement: requirement.to_string(),
            announcement_sha256: answered,
            participant: offer.participant,
            declarer: self.me.clone(),
            offer_hlc,
            awarded_at_ms: now_ms,
            operation_id: award_key(requirement),
            close_sha256: close.sha256(),
            signature: None,
        })
    }

    /// **Commit** a planned award with a receipt under `operation_id = cn/{requirement}/award` —
    /// the plain KV path, for **one declarer per requirement**. Between a plan and its commit
    /// another declarer may have committed; two racing declarers both commit and LWW keeps one
    /// (CN2's sweep shows it). Where two may race, use
    /// [`commit_award_linearizable`](Self::commit_award_linearizable).
    ///
    /// **Keep the [`Award`] this returns**, as you keep the close: any member can write over the plain key, and
    /// [`award_again`](Self::award_again) puts it back. `Ok` means that a reader of this node's store finds it. Refused as
    /// [`CommitmentRefusal::AlreadyAwarded`] when this declarer made another on the same announcement, or this one signed stands and is given
    /// without its signature, and as
    /// [`CommitmentRefusal::AwardNotWritten`], writing nothing, when another award stands in the consensus slot, which readers read
    /// first.
    pub async fn commit_award(&self, award: Award) -> Result<Awarded, CommitmentRefusal> {
        named(award.requirement.clone())?;
        let in_slot = self.agent.consensus().consensus_get(&award_key(&award.requirement)).and_then(|b| decode::<Award>(&b));
        if let Some(standing) = in_slot.filter(|standing| *standing != award) {
            return Err(CommitmentRefusal::AwardNotWritten { standing: Some(Box::new(standing)) });
        }
        // The same award without its signature would take the proof away from every reader.
        if !award.is_signed()
            && let Some(signed) = self.award_of(&award.requirement).filter(|found| found.is_signed() && found.canonical_bytes() == award.canonical_bytes())
        {
            return Err(CommitmentRefusal::AlreadyAwarded(Box::new(signed)));
        }
        // Before the write: one whose receipt is lost may stand all the same, and is this declarer's decision.
        self.decide(&award)?;
        let receipt = self
            .agent
            .kv()
            .set_with_receipt(&OperationId::new(award.operation_id.clone()), award_key(&award.requirement).as_str(), encode(&award))
            .await
            .map_err(CommitmentRefusal::Receipt)?;
        match self.award_of(&award.requirement) {
            Some(found) if found == award => Ok(Awarded { award, receipt }),
            found => Err(CommitmentRefusal::AwardNotWritten { standing: found.map(Box::new) }),
        }
    }

    /// **Put back an award this declarer made and kept**, byte for byte, when something else stands in its place or nothing does; and
    /// have this handle hold it, so that no plan chooses anew. What a declarer does after a restart, with
    /// [`announce_again`](Self::announce_again) and [`reassert_close`](Self::reassert_close). No write, and `Ok`, when it still stands.
    pub async fn award_again(&self, kept: &Award) -> Result<(), CommitmentRefusal> {
        if kept.declarer != self.me {
            return Err(CommitmentRefusal::NotTheDeclarer { declarer: kept.declarer.clone(), me: self.me.clone() });
        }
        self.decide(kept)?;
        if self.award_of(&kept.requirement).as_ref() == Some(kept) { Ok(()) } else { self.commit_award(kept.clone()).await.map(|_| ()) }
    }

    /// **Award** the requirement by `rule` over the offers made by its deadline, writing the award
    /// **with a receipt** under `operation_id = cn/{requirement}/award`. Refused — not overwritten —
    /// when an award already exists; refused visibly when nobody offered. Plan, then commit.
    pub async fn award(&self, requirement: &str, rule: AwardRule, now_ms: u64) -> Result<Awarded, CommitmentRefusal> {
        let award = self.plan_award(requirement, rule, now_ms)?;
        self.commit_award(award).await
    }

    /// **Commit a planned award linearizably** (CN2): through a consensus round on the slot
    /// `cn/{requirement}/award`, so that of two declarers racing exactly one commits and the other
    /// is `AlreadyAwarded` **with the committed award** — the plan's *"a `group_propose` round where
    /// the award must be linearizable"*. A round with no commit before its deadline is
    /// [`CommitmentRefusal::AwardUnknown`]: the award may have committed elsewhere, and a retry
    /// resolves it. So is one that heard that the slot is decided, for a record that has not come within 1 s. The commit receipt says what the cluster agreed and, separately, whether this
    /// node has it on disk.
    ///
    /// **What "agreed" rests on.** Usually this node counted a quorum's votes. When another proposer carried this round
    /// through, it rests on this node's own acceptance and one gossiped decision record, which holds no votes and no
    /// signature: a member that heard the round could have written it (`mycelium::ConsensusResult::Committed`).
    ///
    /// The committed record is reported **as what it is**: this requirement's award is `AlreadyAwarded`
    /// (unverified — any member that commits a forgery first holds the slot; see
    /// [`commit_award_linearizable_verified`](Self::commit_award_linearizable_verified)), a record for
    /// another requirement or operation is [`CommitmentRefusal::SlotHoldsAnotherRecord`], one made on another announcement of it is
    /// [`CommitmentRefusal::AwardAnswersAnotherAnnouncement`], and only bytes
    /// that are not an award at all are `Encoding`.
    pub async fn commit_award_linearizable(&self, award: Award) -> Result<AwardedLinearizable, CommitmentRefusal> {
        self.commit_linearizable_inner(award, None).await
    }

    /// [`commit_award_linearizable`](Self::commit_award_linearizable) on the checked path: a committed
    /// award counts as `AlreadyAwarded` only when `declarer` signed it; one nobody trusted signed is
    /// [`CommitmentRefusal::UnprovenAwardHolds`] — the slot is taken, and this says so rather than
    /// reporting it as the award.
    ///
    /// **`award` is judged the same way first**, before the round, since the slot is decided once and for good: it must answer
    /// `announcement`, the one the caller holds ([`CommitmentRefusal::AwardNotForThisAnnouncement`]), which `declarer` signed
    /// ([`CommitmentRefusal::AnnouncementUnproven`]), and be signed by `declarer` ([`CommitmentRefusal::AwardUnproven`]).
    pub async fn commit_award_linearizable_verified<K: IntoIterator<Item = [u8; 32]>>(
        &self,
        announcement: &Announcement,
        award: Award,
        declarer: &str,
        resolve: impl Fn(&str) -> K,
    ) -> Result<AwardedLinearizable, CommitmentRefusal> {
        // The declarer is pinned, so its keys are resolved once, before the round — nothing to hold across it.
        let by = self.proven(announcement, declarer, resolve)?;
        if award.requirement != announcement.requirement
            || award.operation_id != award_key(&award.requirement)
            || award.announcement_sha256 != announcement.sha256()
        {
            return Err(CommitmentRefusal::AwardNotForThisAnnouncement);
        }
        if !awarded_by(&award, declarer, &by) {
            return Err(CommitmentRefusal::AwardUnproven);
        }
        self.commit_linearizable_inner(award, Some((declarer, by))).await
    }

    async fn commit_linearizable_inner(
        &self,
        award: Award,
        trusted: Option<(&str, (FleetId, Vec<PublicKey>))>,
    ) -> Result<AwardedLinearizable, CommitmentRefusal> {
        named(award.requirement.clone())?;
        if award.declarer == self.me
            && let Some(kept) = self.minted().awards.get(&award.announcement_sha256)
            && kept.canonical_bytes() != award.canonical_bytes()
        {
            return Err(CommitmentRefusal::AlreadyAwarded(Box::new(kept.clone())));
        }
        let slot = award_key(&award.requirement);
        // An award is an exclusive outcome (P2, #601's review): marked safety-sensitive and decided where the
        // fleet decides those — its exclusive-default electorate group, or the whole cluster when none is declared.
        match self.agent.consensus().exclusive_propose_receipt(&slot, encode(&award), ConsensusConfig::default()).await {
            Ok(commit) => {
                // The slot decided it, whatever this handle held.
                let _ = self.decide(&award);
                Ok(AwardedLinearizable { award, commit })
            }
            Err(CommitError::Superseded { .. }) => {
                // Another member's acceptor can say that the slot is decided before the record is here: waited for, up to
                // 1 s, and unknown if it does not come (a retry reads it), which is not "no award".
                let read = || self.agent.consensus().consensus_get(&slot);
                let Some(record) = settled_record(read).await else { return Err(CommitmentRefusal::AwardUnknown { ballots_tried: 0 }) };
                let committed: Award = decode(&record)
                    .ok_or_else(|| CommitmentRefusal::Encoding("superseded, and the committed record is not an award".into()))?;
                if committed.requirement != award.requirement || committed.operation_id != slot {
                    return Err(CommitmentRefusal::SlotHoldsAnotherRecord {
                        requirement: committed.requirement,
                        operation_id: committed.operation_id,
                    });
                }
                match trusted {
                    Some((declarer, by)) if !awarded_by(&committed, declarer, &by) => {
                        Err(CommitmentRefusal::UnprovenAwardHolds(Box::new(committed)))
                    }
                    _ if committed.announcement_sha256 != award.announcement_sha256 => {
                        Err(CommitmentRefusal::AwardAnswersAnotherAnnouncement(Box::new(committed)))
                    }
                    _ => Err(CommitmentRefusal::AlreadyAwarded(Box::new(committed))),
                }
            }
            Err(CommitError::DeliveryUnknown { ballots_tried, .. }) => Err(CommitmentRefusal::AwardUnknown { ballots_tried }),
            Err(other) => Err(CommitmentRefusal::NotCommitted(other.to_string())),
        }
    }

    /// [`plan_award`](Self::plan_award) then [`commit_award_linearizable`](Self::commit_award_linearizable).
    pub async fn award_linearizable(
        &self,
        requirement: &str,
        rule: AwardRule,
        now_ms: u64,
    ) -> Result<AwardedLinearizable, CommitmentRefusal> {
        let award = self.plan_award(requirement, rule, now_ms)?;
        self.commit_award_linearizable(award).await
    }

    /// **Commit a planned award under the acceptor's mandate** (CN3): the mandate must be the
    /// acceptor's own, and `authority` — the requirement's scope, at its installed epoch — must
    /// authorize the operation `accept` for it *now*. A stale holder's award, minted under an epoch
    /// the resource has moved past, is [`CommitmentRefusal::Mandate`] with
    /// `MandateRefusal::Superseded { installed, presented }`. The check runs **before any write**;
    /// a passing check commits linearizably. Where a deployment has no mandates, use
    /// [`commit_award_linearizable`](Self::commit_award_linearizable) — this method is not a
    /// mandate check that can be skipped, it is one that is either made or not called.
    pub async fn commit_award_under_mandate(
        &self,
        award: Award,
        acceptor: &Mandate,
        authority: &ResourceAuthority,
        now_ms: u64,
    ) -> Result<AwardedLinearizable, CommitmentRefusal> {
        if acceptor.holder.as_str() != award.participant {
            return Err(CommitmentRefusal::MandateNotTheAcceptors {
                holder: acceptor.holder.as_str().to_string(),
                acceptor: award.participant,
            });
        }
        authority.check(acceptor, "accept", now_ms).map_err(CommitmentRefusal::Mandate)?;
        self.commit_award_linearizable(award).await
    }

    /// The award, if the requirement has one: a linearizable award (the consensus slot) first, then
    /// a plain one (the KV head).
    ///
    /// **What it checks, and what it cannot.** A record is reported only when it names *this*
    /// requirement and the operation `cn/{requirement}/award` — a record copied from another
    /// requirement's slot (any member can write the head) is not this requirement's award and is not
    /// reported, and does not block an award as `AlreadyAwarded`. Whether the declarer it names made
    /// it needs the declarer's key, which this crate does not hold: that is
    /// [`award_of_verified`](Self::award_of_verified), and an award read here is **unproven** in the
    /// crate's usual sense — a claim, until a signature under the declarer the caller trusts says
    /// otherwise. Any member can write a record that passes this read. Which announcement it answers is in
    /// [`Award::announcement_sha256`]; an earlier one's is reported too.
    pub fn award_of(&self, requirement: &str) -> Option<Award> {
        let slot = award_key(requirement);
        let award: Award = self
            .agent
            .consensus()
            .consensus_get(&slot)
            .and_then(|b| decode(&b))
            .or_else(|| self.agent.kv().get(&slot).and_then(|b| decode(&b)))?;
        (award.requirement == requirement && award.operation_id == slot).then_some(award)
    }

    /// The award, if the requirement has one **and `declarer` signed it** — the read a participant
    /// that cares about provenance should make before acting on an acceptance.
    ///
    /// `declarer` is **pinned by the caller** — whom the caller knows to have announced the
    /// requirement — never read from the announcement head, which is unsigned and writable: a check
    /// against the head fell in two writes (rewrite the head's declarer, then sign the award with that
    /// key; #609's review, finding 4). `announcement` is the one the caller holds; the head is not read. Reported only when
    /// [`award_of`](Self::award_of)'s checks pass, `declarer` signed the announcement, the award answers it,
    /// the award names `declarer`, and its signature verifies under the key `resolve` gives for
    /// `declarer`. `resolve` returning `None` drops the award: a key we cannot find is not a key we may
    /// assume. The `require_identity_proofs` caveat every signature in this crate carries applies.
    pub fn award_of_verified<K: IntoIterator<Item = [u8; 32]>>(
        &self,
        announcement: &Announcement,
        declarer: &str,
        resolve: impl Fn(&str) -> K,
    ) -> Option<Award> {
        let by = self.proven(announcement, declarer, resolve).ok()?;
        self.award_of(&announcement.requirement).filter(|award| {
            award.announcement_sha256 == announcement.sha256() && awarded_by(award, declarer, &by)
        })
    }

    /// **Report** against `award`: what became of the work, or that it is unknown. Signed with `key` when one is given; unsigned
    /// means unproven. [`CommitmentRefusal::NoFleet`], writing nothing, when a key is given on a node of no fleet.
    pub fn report(
        &self,
        award: &Award,
        outcome: Outcome,
        key: Option<&ed25519_dalek::SigningKey>,
        now_ms: u64,
    ) -> Result<u64, CommitmentRefusal> {
        let signer = self.signer(key)?;
        let mut r = Report {
            requirement: award.requirement.clone(),
            announcement_sha256: award.announcement_sha256.clone(),
            participant: self.me.clone(),
            outcome,
            operation_id: award.operation_id.clone(),
            reported_at_ms: now_ms,
            signature: None,
        };
        if let Some((fleet, k)) = signer {
            r = r.signed(fleet, k);
        }
        Ok(self.agent.kv().append(&reports_stream(&r.requirement), encode(&r)))
    }

    /// The awardee's own reports on `award`, in log order: about its announcement, and signed under the key `resolve` gives for the
    /// participant the award names. Anybody else's, and an unsigned one, are left out.
    pub fn reports_verified<K: IntoIterator<Item = [u8; 32]>>(&self, award: &Award, resolve: impl Fn(&str) -> K) -> Vec<Report> {
        let Ok(fleet) = self.fleet_id() else { return Vec::new() };
        let keys = read_keys(resolve(&award.participant));
        self.reports(&award.requirement)
            .into_iter()
            .filter(|r| {
                (&r.participant, &r.operation_id, &r.announcement_sha256) == (&award.participant, &award.operation_id, &award.announcement_sha256)
                    && holds(&domain::COMMITMENT_REPORT, fleet, &keys, &r.canonical_bytes(), r.signature.as_ref())
            })
            .collect()
    }

    /// Every report on the requirement, in log order — only records that name this requirement.
    pub fn reports(&self, requirement: &str) -> Vec<Report> {
        self.agent
            .kv()
            .scan_log(&reports_stream(requirement), 0, u64::MAX)
            .into_iter()
            .filter_map(|e| decode::<Report>(&e.value))
            .filter(|r| r.requirement == requirement)
            .collect()
    }

    /// **Assess** whether the requirement was satisfied, as `announcement` states it — by this participant, whoever it is.
    /// Signed with `key` when one is given; unsigned means unproven. [`CommitmentRefusal::NoFleet`], writing nothing, when a
    /// key is given on a node of no fleet.
    pub fn assess(
        &self,
        announcement: &Announcement,
        satisfied: bool,
        note: impl Into<String>,
        key: Option<&ed25519_dalek::SigningKey>,
        now_ms: u64,
    ) -> Result<u64, CommitmentRefusal> {
        let signer = self.signer(key)?;
        let mut a = Assessment {
            requirement: announcement.requirement.clone(),
            announcement_sha256: announcement.sha256(),
            assessor: self.me.clone(),
            satisfied,
            note: note.into(),
            assessed_at_ms: now_ms,
            signature: None,
        };
        if let Some((fleet, k)) = signer {
            a = a.signed(fleet, k);
        }
        Ok(self.agent.kv().append(&assessments_stream(&a.requirement), encode(&a)))
    }

    /// The assessments of `announcement`, the one the caller holds, each signed under the key `resolve` gives for the assessor it
    /// names. Whose word counts is the caller's to say.
    pub fn assessments_verified<K: IntoIterator<Item = [u8; 32]>>(&self, announcement: &Announcement, resolve: impl Fn(&str) -> K) -> Vec<Assessment> {
        let Ok(fleet) = self.fleet_id() else { return Vec::new() };
        let answered = announcement.sha256();
        self.assessments(&announcement.requirement)
            .into_iter()
            .filter(|a| a.announcement_sha256 == answered && holds(&domain::COMMITMENT_ASSESSMENT, fleet, &read_keys(resolve(&a.assessor)), &a.canonical_bytes(), a.signature.as_ref()))
            .collect()
    }

    /// Every assessment on the requirement, in log order — only records that name this requirement.
    pub fn assessments(&self, requirement: &str) -> Vec<Assessment> {
        self.agent
            .kv()
            .scan_log(&assessments_stream(requirement), 0, u64::MAX)
            .into_iter()
            .filter_map(|e| decode::<Assessment>(&e.value))
            .filter(|a| a.requirement == requirement)
            .collect()
    }
}

/// A requirement's name, if it is one.
fn named(requirement: String) -> Result<String, CommitmentRefusal> {
    if requirement.is_empty() || requirement.contains('/') { Err(CommitmentRefusal::Name(requirement)) } else { Ok(requirement) }
}

fn encode<T: Serialize>(t: &T) -> Bytes {
    Bytes::from(serde_json::to_vec(t).unwrap_or_default())
}
fn decode<T: for<'de> Deserialize<'de>>(b: &[u8]) -> Option<T> {
    serde_json::from_slice(b).ok()
}

/// The slot's record, read until it is here, for up to 1 s: a proposal can hear that a slot is decided before the record comes.
async fn settled_record(read: impl Fn() -> Option<Bytes>) -> Option<Bytes> {
    for _ in 0..40 {
        if let Some(record) = read() { return Some(record); }
        mycelium::sim_seam::sleep_ms("cn/award-converge", 25).await;
    }
    read()
}

#[cfg(test)]
mod tests {
    use super::*;
    use mycelium::{GossipConfig, NodeId};

    /// A fixed deadline (2096 in ms) the tests close at — a constant, so the sim-replay test's recording
    /// and replay announce and close with the same bytes.
    const FAR_DEADLINE: u64 = 4_000_000_000_000;

    /// The digest stays what it is, whatever version of `sha2` computes it: taken with 0.10.9.
    #[test]
    fn a_records_hash_is_pinned() {
        assert_eq!(sha256_hex(b"hello commitment"), "6b7b142b5f7a6464dfef6836c525a314c411566b64e1e37980f40155cafa7656");
    }

    /// The announcement that stands, as a caller that read it and kept it holds it.
    fn head(net: &ContractNet, requirement: &str) -> Announcement {
        net.announcement(requirement).expect("announced")
    }

    fn offer(participant: &str) -> Offer {
        Offer { requirement: "r".into(), announcement_sha256: String::new(), participant: participant.into(), bid: "".into(), offered_at_ms: 0, signature: None }
    }

    #[test]
    fn the_rule_awards_the_lowest_participant_and_the_earlier_offer_on_a_tie() {
        let offers = vec![(30, offer("driver-c")), (10, offer("driver-a")), (20, offer("driver-a"))];
        let (hlc, o) = AwardRule::LowestParticipant.choose(&offers).unwrap();
        assert_eq!((*hlc, o.participant.as_str()), (10, "driver-a"));
        assert!(AwardRule::LowestParticipant.choose(&[]).is_none(), "nothing to award is None, not a panic");
    }

    /// A node with a `[tls]` identity: a fleet of its own. Its files are read at the start and gone after it.
    async fn live() -> Arc<GossipAgent> {
        for _ in 0..16 {
            let port = mycelium::test_util::alloc_port();
            let cert_dir = std::env::temp_dir().join(format!("myc-cn-{port}"));
            let _ = std::fs::remove_dir_all(&cert_dir);
            let agent = Arc::new(GossipAgent::new(
                NodeId::new("127.0.0.1", port).unwrap(),
                {
                    let mut cfg = GossipConfig::default();
                    cfg.bind_port = port;
                    let mut tls = mycelium::config::TlsConfig::default();
                    tls.auto_cert_dir = cert_dir.clone();
                    cfg.tls = Some(tls);
                    cfg
                },
            ));
            let started = agent.start().await.is_ok();
            let _ = std::fs::remove_dir_all(&cert_dir);
            if started {
                return agent;
            }
        }
        panic!("could not bind a gossip port");
    }

    #[tokio::test]
    async fn one_award_per_requirement_with_a_receipt_and_a_second_is_refused_not_overwritten() {
        let agent = live().await;
        let hub = ContractNet::new(Arc::clone(&agent), "hub");
        let a = ContractNet::new(Arc::clone(&agent), "driver-b");
        let b = ContractNet::new(Arc::clone(&agent), "driver-a");

        assert!(a.offer("pickup-1", "5 km", 1).is_none(), "an offer needs an announcement to offer against");
        hub.announce("pickup-1", "2 crates, 14:00", "delivered before 15:00", FAR_DEADLINE, 0).unwrap();
        assert!(a.offer("pickup-1", "5 km", 1).is_some());
        assert!(b.offer("pickup-1", "9 km", 2).is_some());
        hub.close(&head(&hub, "pickup-1"), None, FAR_DEADLINE).expect("the declarer closes");

        let awarded = hub.award("pickup-1", AwardRule::LowestParticipant, 50).await.expect("awarded");
        assert_eq!(awarded.award.participant, "driver-a", "the lowest participant, not the first offer");
        assert_eq!(awarded.receipt.operation_id.as_str(), "cn/pickup-1/award");
        assert_eq!(awarded.receipt.application, mycelium::LocalApplication::Applied);
        assert_eq!(hub.award_of("pickup-1").as_ref().map(|x| x.participant.as_str()), Some("driver-a"));

        match hub.award("pickup-1", AwardRule::LowestParticipant, 60).await {
            Err(CommitmentRefusal::AlreadyAwarded(existing)) => assert_eq!(existing.participant, "driver-a"),
            other => panic!("a second award must be refused, got {other:?}"),
        }
        assert_eq!(hub.award_of("pickup-1").unwrap().awarded_at_ms, 50, "the first award stands untouched");
        agent.shutdown().await;
    }

    #[tokio::test]
    async fn no_offers_and_late_offers_are_visible_states_not_awards() {
        let agent = live().await;
        let hub = ContractNet::new(Arc::clone(&agent), "hub");
        let d = ContractNet::new(Arc::clone(&agent), "driver-a");
        assert!(matches!(hub.award("nothing", AwardRule::LowestParticipant, 0).await, Err(CommitmentRefusal::NotAnnounced)));
        hub.announce("pickup-2", "1 crate", "any time today", 100, 0).unwrap();
        assert!(matches!(hub.award("pickup-2", AwardRule::LowestParticipant, 10).await, Err(CommitmentRefusal::NotClosed)));
        assert!(matches!(hub.close(&head(&hub, "pickup-2"), None, 10), Err(CommitmentRefusal::BeforeDeadline { .. })), "not before the deadline");
        assert!(matches!(d.close(&head(&d, "pickup-2"), None, 100), Err(CommitmentRefusal::NotTheDeclarer { .. })), "only the declarer closes");
        hub.close(&head(&hub, "pickup-2"), None, 100).expect("closed at the deadline, naming nothing");
        assert!(matches!(hub.award("pickup-2", AwardRule::LowestParticipant, 100).await, Err(CommitmentRefusal::NoOffers)));
        d.offer("pickup-2", "late", 50); // appended after the close, with an early stamp
        assert!(matches!(hub.award("pickup-2", AwardRule::LowestParticipant, 200).await, Err(CommitmentRefusal::NoOffers)),
            "an offer after the close is not considered, whatever its stamp");
        assert!(matches!(hub.close(&head(&hub, "pickup-2"), None, 300), Err(CommitmentRefusal::AlreadyClosed(_))), "closed once");
        assert_eq!(hub.offers("pickup-2").len(), 1, "but it is on the record");
        agent.shutdown().await;
    }

    /// CN2's witness and its rule, as an **explicit interleaving** — the kernel has no scheduler
    /// seam yet, so the race is written out rather than scheduled. Plain path: A plans, B plans,
    /// A commits, B commits — both `Ok`, and the head holds B's: a double award, kept by LWW. The
    /// linearizable path, same order: A commits, B is `AlreadyAwarded` with A's award. Both
    /// declarers are on one node, so consensus is local: this shows the mechanism, not a
    /// multi-node race.
    #[tokio::test]
    async fn two_declarers_racing_the_plain_award_both_win_but_the_linearizable_award_refuses_the_second() {
        let agent = live().await;
        let hub_a = ContractNet::new(Arc::clone(&agent), "hub-a");
        let hub_b = ContractNet::new(Arc::clone(&agent), "hub-b");
        let d = ContractNet::new(Arc::clone(&agent), "driver-a");

        hub_a.announce("plain", "1 crate", "any", FAR_DEADLINE, 0).unwrap();
        d.offer("plain", "3 km", 1);
        hub_a.close(&head(&hub_a, "plain"), None, FAR_DEADLINE).unwrap();
        let plan_a = hub_a.plan_award("plain", AwardRule::LowestParticipant, 10).unwrap();
        let plan_b = hub_b.plan_award("plain", AwardRule::LowestParticipant, 11).unwrap();
        assert!(hub_a.commit_award(plan_a).await.is_ok());
        assert!(hub_b.commit_award(plan_b).await.is_ok(), "the plain path lets the second commit too");
        assert_eq!(hub_a.award_of("plain").unwrap().declarer, "hub-b", "LWW kept the later write: a double award, silently");

        hub_a.announce("linear", "1 crate", "any", FAR_DEADLINE, 0).unwrap();
        d.offer("linear", "3 km", 1);
        hub_a.close(&head(&hub_a, "linear"), None, FAR_DEADLINE).unwrap();
        let plan_a = hub_a.plan_award("linear", AwardRule::LowestParticipant, 10).unwrap();
        let plan_b = hub_b.plan_award("linear", AwardRule::LowestParticipant, 11).unwrap();
        let first = hub_a.commit_award_linearizable(plan_a).await.expect("the first round commits");
        assert_eq!(first.award.declarer, "hub-a");
        match hub_b.commit_award_linearizable(plan_b).await {
            Err(CommitmentRefusal::AlreadyAwarded(existing)) => assert_eq!(existing.declarer, "hub-a"),
            other => panic!("the second declarer must be refused with the committed award, got {other:?}"),
        }
        assert_eq!(hub_b.award_of("linear").unwrap().declarer, "hub-a", "and everyone reads the one award");
        agent.shutdown().await;
    }

    /// A slot heard decided before its record is here is waited for, and one that never comes is `None`, which the award
    /// answers `AwardUnknown`. It was read once, and called "not an award".
    #[tokio::test]
    async fn a_decided_slots_record_is_waited_for() {
        let reads = std::sync::atomic::AtomicU32::new(0);
        let late = || (reads.fetch_add(1, std::sync::atomic::Ordering::Relaxed) >= 5).then(|| Bytes::from_static(b"award"));
        assert_eq!(settled_record(late).await.as_deref(), Some(b"award".as_slice()), "read before it had come");
        assert_eq!(settled_record(|| None).await, None);
    }

    /// CN2's replay half, as far as it goes today — **a pin on a gap, not a claim**. A linearizable
    /// award recorded under the kernel on a whole node and replayed on the same identity
    /// **diverges**, and the divergence is the one the inventory predicted: at seq 7 the recording
    /// has the membership governor's `rng jitter` draw and the replay has the award round's
    /// `consensus/defer` timer — two tasks whose interleaving belongs to the scheduler, and no seam
    /// owns it (`replay-nondeterminism-inventory.md` §2.3, the unrouted `select!` row). The award's
    /// own effects replay; the node's do not. This test asserts the divergence *happens* and names
    /// it, so the day the scheduler seam lands it fails and is flipped into the claim.
    ///
    /// (A first attempt replayed on a node with a fresh port and diverged earlier, at a gossip
    /// `try_send`: the shard a key maps to hashes the key, and the key carries the node id. Not
    /// nondeterminism — a different node. Both runs now share one identity.)
    #[tokio::test]
    async fn a_whole_node_recording_of_a_linearizable_award_replays_under_the_scheduler_seam() {
        use mycelium::sim_seam::{install, take, SimContext};
        use mycelium_sim::{Kernel, Sources, Trace};

        async fn run(kernel: Kernel, port: u16, paused: bool) -> (Trace, Award) {
            install(SimContext {
                kernel,
                sources: Sources::seeded(7, 1_789_000_000_000),
                node: "n1".into(),
                offsets: Default::default(),
            });
            if paused {
                mycelium::sim_seam::pause_clock_for_replay();
            }
            let agent = Arc::new(GossipAgent::new(
                NodeId::new("127.0.0.1", port).unwrap(),
                {
                    let mut cfg = GossipConfig::default();
                    cfg.bind_port = port;
                    cfg
                },
            ));
            agent.start().await.expect("the node binds its port");
            let hub = ContractNet::new(Arc::clone(&agent), "hub");
            let d = ContractNet::new(Arc::clone(&agent), "driver-a");
            hub.announce("replayed", "1 crate", "any", FAR_DEADLINE, 0).unwrap();
            d.offer("replayed", "2 km", 1);
            hub.close(&head(&hub, "replayed"), None, FAR_DEADLINE).expect("closes");
            let awarded = hub.award_linearizable("replayed", AwardRule::LowestParticipant, 10).await.expect("awarded");
            agent.shutdown().await;
            let ctx = take().expect("the kernel was installed on this thread");
            (ctx.kernel.trace().clone(), awarded.award)
        }

        let port = mycelium::test_util::alloc_port();
        let (trace, recorded) = run(Kernel::recording(), port, false).await;
        assert!(trace.len() > 6, "the round touched the seams: {} entries", trace.len());
        assert_eq!(recorded.participant, "driver-a");

        // The claim. The replay runs on the same thread (current-thread runtime), so the installed
        // kernel is the one it sees; a divergence panics inside `run`, which the join reports.
        let armed = tokio::spawn(run(Kernel::replaying(trace.clone()), port, true)).await;
        take();
        mycelium::sim_seam::resume_clock_after_replay();
        let (_, replayed) = armed.expect("the whole node's tasks keep their recorded order under the scheduler seam");
        assert_eq!(replayed.participant, recorded.participant, "and the award replays to the same acceptor");

        // The plant: the identical trace, the identical node, the arm disarmed. It must still
        // diverge — otherwise the claim above is about luck rather than about the seam.
        let unarmed = tokio::spawn(run(Kernel::replaying(trace), port, false)).await;
        take();
        let err = unarmed.expect_err("without the paused clock a whole-node replay still diverges");
        let msg = err.into_panic().downcast_ref::<String>().cloned().unwrap_or_default();
        assert!(msg.contains("replay diverged"), "the failure is a divergence, not something else: {msg}");
    }

    fn mandate_for(holder: &str, epoch: u64) -> Mandate {
        use mycelium::mandate::{PrincipalId, TermId};
        Mandate {
            holder: PrincipalId::new(holder).unwrap(),
            established_by: PrincipalId::new("coop-board").unwrap(),
            purpose: "drive pickups".into(),
            scope: "redistribution/pickups".into(),
            operations: vec!["accept".into()],
            epoch,
            term: TermId::new(format!("term-{epoch}")).unwrap(),
            valid_from_ms: 0,
            valid_until_ms: u64::MAX,
        }
    }

    /// CN3 — the negative case: the acceptor's mandate is checked against the resource's installed
    /// epoch **before** the award is written. A holder whose mandate was minted under epoch 1 is
    /// refused once the resource has installed epoch 2 — `Superseded { installed: 2, presented: 1 }`
    /// — and nothing was written; a mandate that is not the acceptor's own is refused by name; a
    /// current mandate's award commits, linearizably.
    #[tokio::test]
    async fn a_stale_holders_award_is_refused_as_superseded_before_any_write() {
        let agent = live().await;
        let hub = ContractNet::new(Arc::clone(&agent), "hub");
        let d = ContractNet::new(Arc::clone(&agent), "driver-a");
        hub.announce("mandated", "2 crates", "before close", FAR_DEADLINE, 0).unwrap();
        d.offer("mandated", "4 km", 1);
        hub.close(&head(&hub, "mandated"), None, FAR_DEADLINE).unwrap();
        let authority = ResourceAuthority::new("redistribution/pickups", 2);

        let stale = mandate_for("driver-a", 1);
        let plan = hub.plan_award("mandated", AwardRule::LowestParticipant, 10).unwrap();
        match hub.commit_award_under_mandate(plan.clone(), &stale, &authority, 10).await {
            Err(CommitmentRefusal::Mandate(MandateRefusal::Superseded { installed, presented })) => {
                assert_eq!((installed, presented), (2, 1));
            }
            other => panic!("a stale holder must be refused as superseded, got {other:?}"),
        }
        assert!(hub.award_of("mandated").is_none(), "refused before any write");

        let someone_elses = mandate_for("driver-b", 2);
        match hub.commit_award_under_mandate(plan.clone(), &someone_elses, &authority, 10).await {
            Err(CommitmentRefusal::MandateNotTheAcceptors { holder, acceptor }) => {
                assert_eq!((holder.as_str(), acceptor.as_str()), ("driver-b", "driver-a"));
            }
            other => panic!("another holder's mandate must be refused by name, got {other:?}"),
        }
        assert!(hub.award_of("mandated").is_none(), "still nothing written");

        let current = mandate_for("driver-a", 2);
        let awarded = hub.commit_award_under_mandate(plan, &current, &authority, 10).await.expect("a current mandate commits");
        assert_eq!(awarded.award.participant, "driver-a");
        assert_eq!(hub.award_of("mandated").unwrap().participant, "driver-a");
        agent.shutdown().await;
    }

    #[tokio::test]
    async fn reports_and_assessments_round_trip_and_an_unsigned_assessment_never_verifies() {
        use ed25519_dalek::SigningKey;
        let agent = live().await;
        let hub = ContractNet::new(Arc::clone(&agent), "hub");
        let d = ContractNet::new(Arc::clone(&agent), "driver-a");
        let auditor = ContractNet::new(Arc::clone(&agent), "food-bank-auditor");
        hub.announce("pickup-3", "3 crates", "signed off by the receiving pantry", FAR_DEADLINE, 0).unwrap();
        d.offer("pickup-3", "2 km", 1);
        hub.close(&head(&hub, "pickup-3"), None, FAR_DEADLINE).unwrap();
        let awarded = hub.award("pickup-3", AwardRule::LowestParticipant, 10).await.unwrap();

        let driver_key = SigningKey::from_bytes(&[4u8; 32]);
        d.report(&awarded.award, Outcome::Fulfilled, Some(&driver_key), 20).expect("signed");
        d.report(&awarded.award, Outcome::Unknown, None, 21).expect("written");
        let reports = hub.reports("pickup-3");
        assert_eq!(reports.len(), 2);
        assert_eq!(reports[0].outcome, Outcome::Fulfilled);
        assert_eq!(reports[1].outcome, Outcome::Unknown, "unknown is a report, not a silence");
        assert!(reports.iter().all(|r| r.operation_id == "cn/pickup-3/award"));
        let proven = hub.reports_verified(&awarded.award, |p| (p == "driver-a").then(|| driver_key.verifying_key().to_bytes()));
        assert_eq!(proven, reports[..1], "the signed one");

        let key = SigningKey::from_bytes(&[3u8; 32]);
        auditor.assess(&head(&auditor, "pickup-3"), true, "pantry signed", Some(&key), 30).expect("signed");
        hub.assess(&head(&hub, "pickup-3"), true, "declarer's own view", None, 31).expect("written");
        let fleet = hub.fleet_id().unwrap();
        let assessments = hub.assessments("pickup-3");
        assert_eq!(assessments.len(), 2);
        assert_eq!(assessments[0].assessor, "food-bank-auditor", "the declarer is not the only permitted assessor");
        assert!(verify_assessment(&assessments[0], fleet, &key.verifying_key().to_bytes()));
        assert!(!verify_assessment(&assessments[0], fleet, &[9u8; 32]), "and not under another key");
        assert!(!assessments[1].is_signed());
        assert!(!verify_assessment(&assessments[1], fleet, &key.verifying_key().to_bytes()), "unsigned never verifies");
        agent.shutdown().await;
    }

    /// **The crate's first rule, with a mechanism under it.**
    ///
    /// *"No component assigns another participant's obligation"* was, until now, a rule with
    /// nothing enforcing it: an offer names its participant in a field, and any member able to
    /// append to the stream could name somebody else. `LowestParticipant` would then dutifully
    /// award that participant work they never offered to do — and every reader of the streams,
    /// checking the award against the offers as the design intends, would agree it was correct.
    ///
    /// The forgery here is the realistic one. `attacker` does not merely *claim* to be `driver-a`:
    /// it signs its forged offer with **its own key**, which is the best a forger can do. It fails
    /// because the key the declarer checks against is the one belonging to the participant the
    /// offer *names*.
    #[tokio::test]
    async fn a_forged_offer_is_not_a_candidate_when_the_declarer_checks_provenance() {
        use ed25519_dalek::SigningKey;
        let agent = live().await;
        let hub = ContractNet::new(Arc::clone(&agent), "hub");
        let driver_a = ContractNet::new(Arc::clone(&agent), "driver-a");
        let driver_b = ContractNet::new(Arc::clone(&agent), "driver-b");
        // The attacker acts under its own name in the mesh and lies in the record.
        let attacker = ContractNet::new(Arc::clone(&agent), "attacker");

        let key_a = SigningKey::from_bytes(&[11u8; 32]);
        let key_b = SigningKey::from_bytes(&[12u8; 32]);
        let key_attacker = SigningKey::from_bytes(&[13u8; 32]);
        let directory = move |participant: &str| -> Option<[u8; 32]> {
            match participant {
                "driver-a" => Some(key_a.verifying_key().to_bytes()),
                "driver-b" => Some(key_b.verifying_key().to_bytes()),
                _ => None,
            }
        };

        hub.announce("pickup-9", "2 crates", "pantry signs off", FAR_DEADLINE, 0).unwrap();
        driver_b.offer_signed(&head(&driver_b, "pickup-9"), "5 km", Some(&SigningKey::from_bytes(&[12u8; 32])), 1).expect("announced");
        // The forgery: an offer NAMING driver-a, signed by the attacker's own key. `driver-a`
        // sorts lowest, so the deterministic rule would award it.
        let forged = Offer {
            requirement: "pickup-9".into(),
            announcement_sha256: head(&hub, "pickup-9").sha256(),
            participant: "driver-a".into(),
            bid: "0 km".into(),
            offered_at_ms: 2,
            signature: None,
        };
        let forged = forged.signed(hub.fleet_id().unwrap(), &key_attacker);
        assert!(verify_offer(&forged, hub.fleet_id().unwrap(), &key_attacker.verifying_key().to_bytes()), "the premise: only the key is wrong");
        agent.kv().append(&offers_stream("pickup-9"), encode(&forged));
        let _ = &attacker; // the attacker's own handle is not needed to write the lie

        // 1. Unchecked, the forgery wins — which is the defect, stated as a test rather than a
        //    worry. This is today's behaviour for a declarer that does not check.
        hub.close(&head(&hub, "pickup-9"), None, FAR_DEADLINE).unwrap();
        let unchecked = hub.plan_award("pickup-9", AwardRule::LowestParticipant, 10).expect("plans");
        assert_eq!(unchecked.participant, "driver-a", "the unchecked path awards the forged offer");

        // 2. Checked, it is not a candidate at all, and the award goes to the real offer.
        let verified = hub.offers_verified(&head(&hub, "pickup-9"), &directory);
        assert_eq!(verified.len(), 1, "only driver-b's own signed offer survives");
        assert_eq!(verified[0].1.participant, "driver-b");
        let checked = hub
            .plan_award_from("pickup-9", AwardRule::LowestParticipant, 10, verified)
            .expect("plans from the verified set");
        assert_eq!(checked.participant, "driver-b", "no component assigns another participant's obligation");

        // Two participants who each signed are each judged by their own key.
        driver_a.offer_signed(&head(&driver_a, "pickup-9"), "3 km", Some(&SigningKey::from_bytes(&[11u8; 32])), 3).expect("announced");
        let both: Vec<String> = hub.offers_verified(&head(&hub, "pickup-9"), &directory).into_iter().map(|(_, o)| o.participant).collect();
        assert_eq!(both, ["driver-b", "driver-a"]);

        // 3. An UNSIGNED offer is not a candidate either — unproven is not the same as trusted,
        //    and a forger who simply omits the signature must not do better than one who tries.
        driver_a.offer("pickup-9", "1 km", 3);
        assert_eq!(
            hub.offers_verified(&head(&hub, "pickup-9"), &directory).len(),
            2,
            "an unsigned offer is unproven, so it is not a candidate on the checked path",
        );

        // 4. A participant with no key in the directory is dropped, not assumed.
        let stranger = ContractNet::new(Arc::clone(&agent), "stranger");
        stranger.offer_signed(&head(&stranger, "pickup-9"), "9 km", Some(&SigningKey::from_bytes(&[14u8; 32])), 4).expect("announced");
        assert!(
            hub.offers_verified(&head(&hub, "pickup-9"), &directory).iter().all(|(_, o)| o.participant != "stranger"),
            "a key we cannot find is not a key we may assume",
        );

        agent.shutdown().await;
    }

    /// Ed25519 over the bare `payload`, the form before the envelope, carried as the envelope's signatures are.
    fn untagged(key: &ed25519_dalek::SigningKey, payload: &[u8]) -> Signature {
        use mycelium_core::sig::forge;
        let secret = SecretKey::ed25519(key);
        let mut hint = [0; 8];
        hint.copy_from_slice(&secret.public().id().as_bytes()[..8]);
        forge::carry(sig::Suite::Ed25519, hint, &forge::raw(&secret, payload))
    }

    /// One signed record of each kind, whose signature covers what `sign` says, and whether this crate's readers take it.
    type Case = (&'static str, Box<dyn Fn(Option<Signature>) -> bool>, Vec<u8>);

    fn one_of_each(agent: &Arc<GossipAgent>, key: &ed25519_dalek::SigningKey) -> Vec<Case> {
        let (fleet, pk) = (agent.fleet_id().unwrap(), key.verifying_key().to_bytes());
        let offer = Offer { announcement_sha256: "ab".into(), ..offer("driver-a") };
        let close = Close {
            requirement: "r".into(), declarer: "hub".into(), deadline_ms: 1, announcement_sha256: "ab".into(), closed_at_ms: 2,
            offers: vec![ClosedOffer { hlc: 3, sha256: "cd".into() }], signature: None,
        };
        let announcement = Announcement {
            requirement: "r".into(), declarer: "hub".into(), terms: "1 crate".into(), criteria: "any".into(), deadline_ms: 1, announced_at_ms: 0,
            signature: None,
        };
        let award = Award {
            requirement: "r".into(), announcement_sha256: "ab".into(), participant: "driver-a".into(), declarer: "hub".into(), offer_hlc: 3,
            awarded_at_ms: 4, operation_id: "cn/r/award".into(), close_sha256: "ef".into(), signature: None,
        };
        let report = Report {
            requirement: "r".into(), announcement_sha256: "ab".into(), participant: "driver-a".into(), outcome: Outcome::Failed("late".into()),
            operation_id: "cn/r/award".into(), reported_at_ms: 6, signature: None,
        };
        let assessment = Assessment {
            requirement: "r".into(), announcement_sha256: "ab".into(), assessor: "auditor".into(), satisfied: true, note: "\"signed\"".into(), assessed_at_ms: 5, signature: None,
        };
        let [n, o, c, a, r, s] = [
            announcement.canonical_bytes(), offer.canonical_bytes(), close.canonical_bytes(), award.canonical_bytes(), report.canonical_bytes(),
            assessment.canonical_bytes(),
        ];
        vec![
            ("commitment/announcement", Box::new(move |signature| verify_announcement(&Announcement { signature, ..announcement.clone() }, fleet, &pk)), n),
            ("commitment/offer", Box::new(move |signature| verify_offer(&Offer { signature, ..offer.clone() }, fleet, &pk)), o),
            ("commitment/close", Box::new(move |signature| verify_close(&Close { signature, ..close.clone() }, fleet, &pk)), c),
            ("commitment/award", Box::new(move |signature| verify_award(&Award { signature, ..award.clone() }, fleet, &pk)), a),
            ("commitment/report", Box::new(move |signature| verify_report(&Report { signature, ..report.clone() }, fleet, &pk)), r),
            ("commitment/assessment", Box::new(move |signature| verify_assessment(&Assessment { signature, ..assessment.clone() }, fleet, &pk)), s),
        ]
    }

    /// **A signature verifies as one kind of record, in one fleet** (`deprecations.md` §284): for each of the six records, the
    /// envelope of its own kind and this fleet verifies; that of each other kind, of another fleet, or no envelope at all, does
    /// not.
    #[tokio::test]
    async fn a_signature_of_another_kind_fleet_or_form_does_not_verify() {
        let agent = live().await;
        let key = ed25519_dalek::SigningKey::from_bytes(&[11u8; 32]);
        let (fleet, elsewhere) = (agent.fleet_id().unwrap(), FleetId::from_bytes([1; 32]).unwrap());
        let cases = one_of_each(&agent, &key);
        agent.shutdown().await;
        let domains = [
            &domain::COMMITMENT_ANNOUNCEMENT, &domain::COMMITMENT_OFFER, &domain::COMMITMENT_CLOSE, &domain::COMMITMENT_AWARD,
            &domain::COMMITMENT_REPORT, &domain::COMMITMENT_ASSESSMENT,
        ];
        for (name, verifies, payload) in &cases {
            for what in domains {
                let same = what.info().name == *name;
                assert_eq!(verifies(Some(sign_as(what, fleet, &key, payload))), same, "{name} signed as {}", what.info().name);
                assert!(!verifies(Some(sign_as(what, elsewhere, &key, payload))), "{name} signed as {} in another fleet", what.info().name);
            }
            // The form before the envelope: Ed25519 over the bare JSON.
            assert!(!verifies(Some(untagged(&key, payload))), "{name} with no envelope");
            assert!(!verifies(None), "{name} unsigned");
        }
    }

    /// **An untagged offer is not a candidate**, read back from the stream it was written to. Seen failing first on 086cccdea,
    /// where every signature here was Ed25519 over the record's bare JSON.
    #[tokio::test]
    async fn an_untagged_offer_is_not_a_candidate() {
        let agent = live().await;
        let hub = ContractNet::new(Arc::clone(&agent), "hub");
        let key = ed25519_dalek::SigningKey::from_bytes(&[11u8; 32]);
        hub.announce("r", "1 crate", "any", FAR_DEADLINE, 0).unwrap();
        let answered = head(&hub, "r").sha256();
        let on_it = || Offer { announcement_sha256: answered.clone(), ..offer("driver-a") };
        let plain = on_it();
        let plain = Offer { signature: Some(untagged(&key, &plain.canonical_bytes())), ..plain };
        agent.kv().append(&offers_stream("r"), encode(&plain));
        // As a release before 3.0 wrote one: the signature a list of numbers. It is not an offer at all.
        let mut old = serde_json::to_value(on_it()).unwrap();
        old["signature"] = serde_json::json!(vec![7u8; 64]);
        agent.kv().append(&offers_stream("r"), serde_json::to_vec(&old).unwrap());
        agent.kv().append(&offers_stream("r"), encode(&on_it().signed(agent.fleet_id().unwrap(), &key)));
        let (read, verified) = (hub.offers("r").len(), hub.offers_verified(&head(&hub, "r"), |_| Some(key.verifying_key().to_bytes())));
        agent.shutdown().await;
        assert_eq!((read, verified.len()), (2, 1), "(offers read, candidates)");
        assert_eq!(verified[0].1, on_it().signed(agent.fleet_id().unwrap(), &key), "the signed one, unchanged by the store");
    }

    /// **The signed bytes, pinned as literals**: each record as JSON in its field order, without a `signature` member. The
    /// envelope around them is pinned by `tests/fixtures/sig-v3/`. An unsigned record is stored as these bytes too.
    #[tokio::test]
    async fn the_signed_payloads_are_pinned() {
        let agent = live().await;
        let payloads: Vec<(&str, String)> = one_of_each(&agent, &ed25519_dalek::SigningKey::from_bytes(&[11u8; 32]))
            .into_iter().map(|(name, _, payload)| (name, String::from_utf8(payload).unwrap())).collect();
        agent.shutdown().await;
        assert_eq!(payloads, [
            ("commitment/announcement", r#"{"requirement":"r","declarer":"hub","terms":"1 crate","criteria":"any","deadline_ms":1,"announced_at_ms":0}"#.to_string()),
            ("commitment/offer", r#"{"requirement":"r","announcement_sha256":"ab","participant":"driver-a","bid":"","offered_at_ms":0}"#.to_string()),
            ("commitment/close", r#"{"requirement":"r","declarer":"hub","deadline_ms":1,"announcement_sha256":"ab","closed_at_ms":2,"offers":[{"hlc":3,"sha256":"cd"}]}"#.to_string()),
            ("commitment/award", r#"{"requirement":"r","announcement_sha256":"ab","participant":"driver-a","declarer":"hub","offer_hlc":3,"awarded_at_ms":4,"operation_id":"cn/r/award","close_sha256":"ef"}"#.to_string()),
            ("commitment/report", r#"{"requirement":"r","announcement_sha256":"ab","participant":"driver-a","outcome":{"Failed":"late"},"operation_id":"cn/r/award","reported_at_ms":6}"#.to_string()),
            ("commitment/assessment", r#"{"requirement":"r","announcement_sha256":"ab","assessor":"auditor","satisfied":true,"note":"\"signed\"","assessed_at_ms":5}"#.to_string()),
        ]);
        assert_eq!(encode(&offer("driver-a")), offer("driver-a").canonical_bytes());
    }

    /// **A node of no fleet neither signs nor checks, and says so**: with a key each verb is refused and writes nothing, where a
    /// silent unsigned record would read as an offer nobody proved. Without one it works as on any node.
    #[tokio::test]
    async fn on_a_node_without_tls_a_key_is_refused_by_name_and_nothing_is_written() {
        let port = mycelium::test_util::alloc_port();
        let mut cfg = GossipConfig::default();
        cfg.bind_port = port;
        let agent = Arc::new(GossipAgent::new(NodeId::new("127.0.0.1", port).unwrap(), cfg));
        agent.start().await.unwrap();
        let hub = ContractNet::new(Arc::clone(&agent), "hub");
        let key = ed25519_dalek::SigningKey::from_bytes(&[11u8; 32]);
        let resolve = |_: &str| Some(key.verifying_key().to_bytes());
        hub.announce("r", "1 crate", "any", 1, 0).unwrap();
        let refused = [
            hub.announce_signed("s", "1 crate", "any", 1, Some(&key), 0).err(),
            hub.offer_signed(&head(&hub, "r"), "1 km", Some(&key), 0).err(),
            hub.close(&head(&hub, "r"), Some(&key), 1).err(),
            hub.assess(&head(&hub, "r"), true, "", Some(&key), 1).err(),
            hub.plan_award_verified(&head(&hub, "r"), AwardRule::LowestParticipant, 1, "hub", resolve).err(),
        ];
        let written = (hub.offers("r").len(), hub.closes("r").len(), hub.assessments("r").len());
        hub.offer("r", "1 km", 0).expect("unsigned");
        hub.close(&head(&hub, "r"), None, 1).expect("unsigned");
        let award = hub.award("r", AwardRule::LowestParticipant, 1).await.expect("the unsigned path").award;
        let reported = (hub.report(&award, Outcome::Fulfilled, Some(&key), 2).err(), hub.reports("r").len(), hub.reports_verified(&award, resolve).len());
        let linearizable = hub.commit_award_linearizable_verified(&head(&hub, "r"), award.clone(), "hub", resolve).await.err();
        let verified = (hub.offers_verified(&head(&hub, "r"), resolve).len(), hub.close_of_verified(&head(&hub, "r"), "hub", resolve), hub.award_of_verified(&head(&hub, "r"), "hub", resolve));
        let decided = agent.consensus().consensus_get("cn/r/award");
        agent.shutdown().await;
        for refusal in refused.into_iter().chain([linearizable]) {
            assert!(matches!(refusal, Some(CommitmentRefusal::NoFleet)), "{refusal:?}");
        }
        assert!(matches!(reported, (Some(CommitmentRefusal::NoFleet), 0, 0)), "{reported:?}");
        assert!(CommitmentRefusal::NoFleet.to_string().contains("[tls]"));
        assert_eq!((written, verified, decided), ((0, 0, 0), (0, None, None), None), "(written with a key, read as verified, decided)");
        assert_eq!(award.participant, "hub");
    }

    /// A signed announcement by `hub`, an offer on it by `driver-a`, both signed.
    async fn announced(terms: &str) -> (Arc<GossipAgent>, ContractNet, ContractNet, std::collections::HashMap<&'static str, ed25519_dalek::SigningKey>, Announcement) {
        let agent = live().await;
        let keys = keys_for(&[("hub", 91), ("driver-a", 92), ("mallory", 93)]);
        let (hub, driver) = (ContractNet::new(Arc::clone(&agent), "hub"), ContractNet::new(Arc::clone(&agent), "driver-a"));
        let first = hub.announce_signed("r", terms, "any", 10, Some(&keys["hub"]), 1).expect("announced");
        driver.offer_signed(&first, "2 km", Some(&keys["driver-a"]), 2).expect("offered");
        (agent, hub, driver, keys, first)
    }

    /// **An offer is a promise about one text**: when the declarer announces other terms under the same name, the offers made on the
    /// earlier ones count for nothing, on either path, and nor does the earlier award. 1e0e96f03 pinned the opposite, on both.
    #[tokio::test]
    async fn a_changed_announcement_drops_the_offers_and_the_award_made_on_the_earlier_one() {
        let (agent, hub, driver, keys, first) = announced("1 crate").await;
        let resolve = |p: &str| keys.get(p).map(|k| k.verifying_key().to_bytes());
        let fleet = hub.fleet_id().unwrap();
        hub.close(&first, Some(&keys["hub"]), 10).expect("closes");
        let plan = hub.plan_award_verified(&first, AwardRule::LowestParticipant, 10, "hub", resolve).expect("plans").signed(fleet, &keys["hub"]);
        let awarded = hub.commit_award(plan).await.expect("commits").award;

        let second = hub.announce_signed("r", "9 crates", "any", 20, Some(&keys["hub"]), 11).expect("announced");
        let stale = driver.offer_signed(&first, "2 km", Some(&keys["driver-a"]), 12).err();
        let close = hub.close(&second, Some(&keys["hub"]), 20).expect("closes");
        let checked = hub.plan_award_verified(&second, AwardRule::LowestParticipant, 20, "hub", resolve).err();
        let plain = hub.plan_award("r", AwardRule::LowestParticipant, 20).err();
        let held = [&first, &second].map(|a| hub.award_of_verified(a, "hub", resolve));
        // The driver judges the new terms and offers again: too late for this close, and it answers the second alone.
        driver.offer_signed(&second, "9 km", Some(&keys["driver-a"]), 21).expect("offered");
        let counts = [&first, &second].map(|a| hub.offers_verified(a, resolve).len());
        agent.shutdown().await;

        assert!(matches!(stale, Some(CommitmentRefusal::HeadDiffers { older: false, .. })), "{stale:?}");
        assert!(close.offers.is_empty(), "the close names no offer on other terms");
        assert!(matches!(checked, Some(CommitmentRefusal::NoOffers)) && matches!(plain, Some(CommitmentRefusal::NoOffers)), "{checked:?} {plain:?}");
        assert_eq!(held, [Some(awarded), None], "the award answers the announcement it was made on");
        assert_eq!(counts, [1, 1]);
    }

    /// **A changed announcement needs a new name to be awarded linearizably**: the slot is decided once, and the refusal says for what.
    #[tokio::test]
    async fn a_slot_decided_for_an_earlier_announcement_says_so() {
        let (agent, hub, driver, keys, first) = announced("1 crate").await;
        let resolve = |p: &str| keys.get(p).map(|k| k.verifying_key().to_bytes());
        let fleet = hub.fleet_id().unwrap();
        let award_on = async |a: &Announcement, now| {
            hub.close(a, Some(&keys["hub"]), now).expect("closes");
            let plan = hub.plan_award_verified(a, AwardRule::LowestParticipant, now, "hub", resolve).expect("plans").signed(fleet, &keys["hub"]);
            (hub.commit_award_linearizable_verified(a, plan.clone(), "hub", resolve).await, hub.commit_award_linearizable(plan).await)
        };
        let (decided, again) = award_on(&first, 10).await;
        let second = hub.announce_signed("r", "9 crates", "any", 20, Some(&keys["hub"]), 11).expect("announced");
        driver.offer_signed(&second, "9 km", Some(&keys["driver-a"]), 12).expect("offered");
        let (checked, plain) = award_on(&second, 20).await;
        agent.shutdown().await;
        assert!(decided.is_ok() && matches!(again, Err(CommitmentRefusal::AlreadyAwarded(_))), "{decided:?} {again:?}");
        for refused in [checked, plain] {
            assert!(matches!(&refused, Err(CommitmentRefusal::AwardAnswersAnotherAnnouncement(a)) if a.announcement_sha256 == first.sha256()), "{refused:?}");
        }
    }

    /// **A declarer that restarts loses nothing**, from what it kept or from the same words. A new handle announces the same terms:
    /// the announcement that stands comes back, and no write is made. One whose head was overwritten meanwhile puts back what it kept,
    /// closes, and awards the offer made before. A deadline computed anew is another announcement.
    #[tokio::test]
    async fn a_restarted_declarer_keeps_its_offers() {
        let (agent, _hub, _driver, keys, first) = announced("1 crate").await;
        let resolve = |p: &str| keys.get(p).map(|k| k.verifying_key().to_bytes());
        let mut watched = agent.kv().subscribe("cn/r");
        watched.mark_unchanged();
        let restarted = ContractNet::new(Arc::clone(&agent), "hub");
        let same = restarted.announce_signed("r", "1 crate", "any", 10, Some(&keys["hub"]), 5).expect("announced");
        restarted.announce_again(&first).expect("it stands");
        let written = watched.has_changed().unwrap();

        let _ = agent.kv().set("cn/r", encode(&Announcement { terms: "90 crates".into(), ..first.clone() }));
        let overwritten = restarted.close(&first, Some(&keys["hub"]), 10).err();
        restarted.announce_again(&first).expect("put back");
        let kept_close = restarted.close(&first, Some(&keys["hub"]), 10).expect("closes");
        let plan = restarted.plan_award_verified(&first, AwardRule::LowestParticipant, 10, "hub", resolve).expect("plans");
        let _ = agent.kv().delete("cn/r");
        restarted.announce_again(&first).expect("put back after a delete");
        let stands = restarted.announcement("r");
        let somebody_else = ContractNet::new(Arc::clone(&agent), "mallory").announce_again(&first).err();
        let anew = restarted.announce_signed("r", "1 crate", "any", 11, Some(&keys["hub"]), 6).expect("announced");
        agent.shutdown().await;

        assert_eq!((same, written), (first.clone(), false), "(what the same words give back, whether anything was written)");
        assert!(matches!(overwritten, Some(CommitmentRefusal::HeadDiffers { .. })), "{overwritten:?}");
        assert_eq!((plan.participant.as_str(), kept_close.offers.len()), ("driver-a", 1), "the offer made before the restart");
        assert_eq!(stands, Some(first.clone()));
        assert!(matches!(somebody_else, Some(CommitmentRefusal::NotTheDeclarer { .. })));
        assert_ne!(anew.sha256(), first.sha256());
    }

    /// **A close that names an offer on other terms does not make it a candidate**: on the plain path any member can append such a close.
    #[tokio::test]
    async fn a_forged_close_cannot_bring_back_an_offer_on_an_earlier_announcement() {
        let agent = live().await;
        let (hub, driver) = (ContractNet::new(Arc::clone(&agent), "hub"), ContractNet::new(Arc::clone(&agent), "driver-a"));
        hub.announce("r", "1 crate", "any", 10, 1).unwrap();
        driver.offer("r", "2 km", 2).expect("announced");
        let second = hub.announce("r", "9 crates", "any", 20, 11).unwrap();
        let old: Vec<ClosedOffer> = hub.offers("r").iter().map(|(hlc, o)| ClosedOffer::of(*hlc, o)).collect();
        let named = old.len();
        forge_close(&agent, "r", serde_json::to_value(Close {
            requirement: "r".into(), declarer: "hub".into(), deadline_ms: 20, announcement_sha256: second.sha256(), closed_at_ms: 20,
            offers: old, signature: None,
        }).unwrap());
        let counted = hub.close_of("r").map(|c| c.offers.len());
        let planned = hub.plan_award("r", AwardRule::LowestParticipant, 20);
        agent.shutdown().await;
        assert_eq!((named, counted), (1, Some(1)), "the premise: the plain path counts the forged close");
        assert!(matches!(planned, Err(CommitmentRefusal::NoOffers)), "{planned:?}");
    }

    /// An announcement the store refuses is not reported as made.
    #[tokio::test]
    async fn an_announcement_that_was_not_written_is_refused_by_name() {
        let agent = live().await;
        let hub = ContractNet::new(Arc::clone(&agent), "hub");
        let made = hub.announce("r", "x".repeat(MAX_CLOSE_WRITE_BYTES + 1), "any", 10, 1).err();
        let stands = hub.announcement("r");
        agent.shutdown().await;
        assert!(matches!(made, Some(CommitmentRefusal::AnnouncementNotWritten)), "{made:?}");
        assert_eq!(stands, None);
    }

    /// **The same words by somebody else, or unsigned, are not this declarer's announcement**: signed `announce` writes its own over them.
    #[tokio::test]
    async fn announcing_the_same_words_does_not_adopt_a_head_the_declarer_did_not_sign() {
        let (agent, hub, _driver, keys, first) = announced("1 crate").await;
        let fleet = hub.fleet_id().unwrap();
        let unsigned = Announcement { signature: None, announced_at_ms: 3, ..first.clone() };
        let adopted = [unsigned.clone(), unsigned.signed(fleet, &keys["mallory"])].map(|forged| {
            let _ = agent.kv().set("cn/r", encode(&forged));
            hub.announce_signed("r", "1 crate", "any", 10, Some(&keys["hub"]), 7).expect("announced")
        });
        agent.shutdown().await;
        for (a, at) in adopted.into_iter().zip([7, 8]) {
            assert!(a.announced_at_ms == at && verify_announcement(&a, fleet, &keys["hub"].verifying_key().to_bytes()), "{a:?}");
        }
    }

    /// **The checked path needs an announcement the pinned declarer signed**: not an unsigned one, not one by another key, and not one
    /// that names another declarer, whose key the caller also has.
    #[tokio::test]
    async fn an_announcement_the_pinned_declarer_did_not_sign_is_refused_by_name() {
        let (agent, hub, _driver, keys, first) = announced("1 crate").await;
        let resolve = |p: &str| keys.get(p).map(|k| k.verifying_key().to_bytes());
        let fleet = hub.fleet_id().unwrap();
        let bare = Announcement { signature: None, ..first.clone() };
        let theirs = Announcement { declarer: "mallory".into(), ..bare.clone() }.signed(fleet, &keys["mallory"]);
        // One key may act under two names: what it signed as another declarer is not the hub's.
        let other_name = Announcement { declarer: "hub-west".into(), ..bare.clone() }.signed(fleet, &keys["hub"]);
        assert_eq!(bare.sha256(), first.sha256(), "the digest is of the text, not of who signed it");
        let forged = [bare.clone(), bare.clone().signed(fleet, &keys["mallory"]), theirs, other_name, Announcement { terms: "90 crates".into(), ..first.clone() }];
        let seen: Vec<_> = forged.iter().map(|f| {
            let _ = agent.kv().set("cn/r", encode(f));
            (
                hub.announcement_of_verified("r", "hub", resolve).is_none(),
                matches!(hub.plan_award_verified(f, AwardRule::LowestParticipant, 10, "hub", resolve), Err(CommitmentRefusal::AnnouncementUnproven)),
                hub.close_of_verified(f, "hub", resolve).is_none() && hub.award_of_verified(f, "hub", resolve).is_none(),
            )
        }).collect();
        let _ = agent.kv().set("cn/r", encode(&bare));
        let closed = hub.close(&bare, Some(&keys["hub"]), 10).err();
        let _ = agent.kv().set("cn/r", encode(&first));
        let genuine = hub.announcement_of_verified("r", "hub", resolve);
        agent.shutdown().await;
        assert_eq!(seen, [(true, true, true); 5], "(head refused, plan refused by name, close and award not found)");
        assert!(matches!(closed, Some(CommitmentRefusal::AnnouncementUnproven)), "a signed close of an unsigned announcement: {closed:?}");
        assert_eq!(genuine, Some(first));
    }

    /// **A report is the awardee's own**: one in its name by somebody else, one it made on another award, and one somebody made in
    /// their own name are all left out.
    #[tokio::test]
    async fn a_report_in_somebody_elses_name_is_not_verified() {
        let (agent, hub, driver, keys, first) = announced("1 crate").await;
        let resolve = |p: &str| keys.get(p).map(|k| k.verifying_key().to_bytes());
        let fleet = hub.fleet_id().unwrap();
        hub.close(&first, Some(&keys["hub"]), 10).expect("closes");
        let award = hub.plan_award_verified(&first, AwardRule::LowestParticipant, 10, "hub", resolve).expect("plans");
        let mallory = ContractNet::new(Arc::clone(&agent), "mallory");
        mallory.report(&award, Outcome::Fulfilled, Some(&keys["mallory"]), 11).expect("written");
        let in_their_name = Report { participant: "driver-a".into(), signature: None, ..hub.reports("r").remove(0) };
        agent.kv().append("cn/r/reports", encode(&in_their_name));
        agent.kv().append("cn/r/reports", encode(&in_their_name.signed(fleet, &keys["mallory"])));
        driver.report(&Award { announcement_sha256: "ab".into(), ..award.clone() }, Outcome::Fulfilled, Some(&keys["driver-a"]), 12).expect("written");
        let before = (hub.reports("r").len(), hub.reports_verified(&award, resolve).len());
        driver.report(&award, Outcome::Failed("the van broke down".into()), Some(&keys["driver-a"]), 13).expect("written");
        let own = hub.reports_verified(&award, resolve);
        agent.shutdown().await;
        assert_eq!(before, (4, 0), "(on the stream, the awardee's)");
        assert_eq!(own.iter().map(|r| r.reported_at_ms).collect::<Vec<_>>(), [13]);
    }

    /// An assessment is of one announcement, and by who signed it.
    #[tokio::test]
    async fn an_assessment_counts_for_its_announcement_and_its_assessor() {
        let (agent, hub, _driver, keys, first) = announced("1 crate").await;
        let resolve = |p: &str| keys.get(p).map(|k| k.verifying_key().to_bytes());
        let mallory = ContractNet::new(Arc::clone(&agent), "mallory");
        mallory.assess(&first, true, "mine", Some(&keys["mallory"]), 11).expect("written");
        hub.assess(&first, true, "unsigned", None, 12).expect("written");
        let forged = Assessment { assessor: "hub".into(), signature: None, ..hub.assessments("r").remove(0) };
        agent.kv().append("cn/r/assessments", encode(&forged.signed(hub.fleet_id().unwrap(), &keys["mallory"])));
        let second = Announcement { terms: "9 crates".into(), ..first.clone() };
        let counts = [&first, &second].map(|a| hub.assessments_verified(a, resolve).into_iter().map(|a| a.assessor).collect::<Vec<_>>());
        agent.shutdown().await;
        assert_eq!(counts, [vec!["mallory".to_string()], vec![]]);
    }

    /// **An award a member hid is put back, never chosen anew.** Two drivers offered, one has the work. The award is written over and
    /// that driver's offer deleted, so the offers alone now say the other driver. Both awards would verify, for one announcement.
    #[tokio::test]
    async fn a_hidden_award_is_put_back_and_never_chosen_anew() {
        let agent = live().await;
        let keys = keys_for(&[("hub", 91), ("driver-a", 92), ("driver-b", 94)]);
        let resolve = |p: &str| keys.get(p).map(|k| k.verifying_key().to_bytes());
        let hub = ContractNet::new(Arc::clone(&agent), "hub");
        let fleet = hub.fleet_id().unwrap();
        let first = hub.announce_signed("r", "1 crate", "any", 10, Some(&keys["hub"]), 1).unwrap();
        for d in ["driver-a", "driver-b"] {
            ContractNet::new(Arc::clone(&agent), d).offer_signed(&first, "2 km", Some(&keys[d]), 2).unwrap();
        }
        hub.close(&first, Some(&keys["hub"]), 10).unwrap();
        let plan = |net: &ContractNet, now| net.plan_award_verified(&first, AwardRule::LowestParticipant, now, "hub", resolve);
        let one = hub.commit_award(plan(&hub, 10).unwrap().signed(fleet, &keys["hub"])).await.unwrap().award;
        let hide = || {
            let _ = agent.kv().set("cn/r/award", Bytes::from_static(b"junk"));
            for (k, v) in agent.kv().scan_prefix("log/cn/r/offers/") {
                if decode::<Offer>(&v).is_some_and(|o| o.participant == "driver-a") {
                    let _ = agent.kv().delete(k.as_ref());
                }
            }
        };
        hide();
        let hidden = hub.award_of_verified(&first, "hub", resolve);
        let (checked, plain) = (plan(&hub, 11).err(), hub.plan_award("r", AwardRule::LowestParticipant, 11).err());
        // Started again: what it kept is all it has.
        let restarted = ContractNet::new(Arc::clone(&agent), "hub");
        let other = plan(&restarted, 11).unwrap().signed(fleet, &keys["hub"]);
        restarted.award_again(&one).await.unwrap();
        let back = hub.award_of_verified(&first, "hub", resolve);
        hide();
        let after_restart = plan(&restarted, 12).err();
        let committed = restarted.commit_award(other.clone()).await.err();
        let in_the_slot = restarted.commit_award_linearizable(other.clone()).await.err();
        let not_its_own = ContractNet::new(Arc::clone(&agent), "mallory").award_again(&one).await.err();
        agent.shutdown().await;

        assert_eq!((one.participant.as_str(), other.participant.as_str()), ("driver-a", "driver-b"), "the premise: the offers left say another");
        assert_eq!((hidden, back), (None, Some(one.clone())));
        for refused in [checked, plain, after_restart, committed, in_the_slot] {
            assert!(matches!(&refused, Some(CommitmentRefusal::AlreadyAwarded(a)) if **a == one), "{refused:?}");
        }
        assert!(matches!(not_its_own, Some(CommitmentRefusal::NotTheDeclarer { .. })), "{not_its_own:?}");
    }

    /// **A slot is decided once, so what goes in is checked first.** An award without the declarer's signature, or of another
    /// announcement, is refused before the round, and the right one is taken after it.
    #[tokio::test]
    async fn an_unproven_award_does_not_reach_the_slot() {
        let (agent, hub, _driver, keys, first) = announced("1 crate").await;
        let resolve = |p: &str| keys.get(p).map(|k| k.verifying_key().to_bytes());
        let fleet = hub.fleet_id().unwrap();
        hub.close(&first, Some(&keys["hub"]), 10).unwrap();
        let plan = hub.plan_award_verified(&first, AwardRule::LowestParticipant, 10, "hub", resolve).unwrap();
        let right = plan.clone().signed(fleet, &keys["hub"]);
        let named_another = Award { declarer: "someone".into(), ..plan.clone() }.signed(fleet, &keys["hub"]);
        let mut unproven = Vec::new();
        for award in [plan.clone(), plan.clone().signed(fleet, &keys["driver-a"]), named_another.clone()] {
            unproven.push(hub.commit_award_linearizable_verified(&first, award, "hub", resolve).await.err());
        }
        let no_key = hub.commit_award_linearizable_verified(&first, right.clone(), "hub", |_: &str| None).await.err();
        let of_another = Award { announcement_sha256: "00".into(), ..plan.clone() }.signed(fleet, &keys["hub"]);
        let of_another = hub.commit_award_linearizable_verified(&first, of_another, "hub", resolve).await.err();
        let empty = agent.consensus().consensus_get("cn/r/award").is_none();
        let taken = hub.commit_award_linearizable_verified(&first, right.clone(), "hub", resolve).await.map(|a| a.award).ok();
        let read = hub.award_of_verified(&first, "hub", resolve);
        // A plain read finds a record signed by the hub's key that names another declarer: not the hub's word.
        let (agent2, hub2, _d, _k, again) = announced("1 crate").await;
        let foreign = Award { announcement_sha256: again.sha256(), ..named_another }.signed(hub2.fleet_id().unwrap(), &keys["hub"]);
        hub2.commit_award(foreign.clone()).await.unwrap();
        let not_named = hub2.award_of_verified(&again, "hub", resolve);
        ContractNet::new(Arc::clone(&agent2), "mallory").commit_award_linearizable(foreign.clone()).await.unwrap();
        hub2.close(&again, Some(&keys["hub"]), 10).unwrap();
        let mine = Award { declarer: "hub".into(), ..foreign }.signed(hub2.fleet_id().unwrap(), &keys["hub"]);
        let held = hub2.commit_award_linearizable_verified(&again, mine, "hub", resolve).await.err();
        agent.shutdown().await;
        agent2.shutdown().await;

        assert!(unproven.iter().all(|r| matches!(r, Some(CommitmentRefusal::AwardUnproven))), "{unproven:?}");
        assert!(matches!(no_key, Some(CommitmentRefusal::AnnouncementUnproven)), "{no_key:?}");
        assert!(matches!(of_another, Some(CommitmentRefusal::AwardNotForThisAnnouncement)), "{of_another:?}");
        assert!(empty, "nothing reached the slot");
        assert_eq!((taken, read), (Some(right.clone()), Some(right)));
        assert_eq!(not_named, None, "the pinned declarer is not the one the award names");
        assert!(matches!(held, Some(CommitmentRefusal::UnprovenAwardHolds(_))), "{held:?}");
    }

    /// **`Ok` says a reader finds the award.** A member that took the consensus slot has readers read its record first: the plain commit is
    /// refused with it, and writes nothing.
    #[tokio::test]
    async fn an_award_nobody_would_read_is_refused() {
        let (agent, hub, _driver, keys, first) = announced("1 crate").await;
        let resolve = |p: &str| keys.get(p).map(|k| k.verifying_key().to_bytes());
        hub.close(&first, Some(&keys["hub"]), 10).unwrap();
        let plan = hub.plan_award_verified(&first, AwardRule::LowestParticipant, 10, "hub", resolve).unwrap().signed(hub.fleet_id().unwrap(), &keys["hub"]);
        let junk = Award { participant: "mallory".into(), signature: None, ..plan.clone() };
        ContractNet::new(Arc::clone(&agent), "mallory").commit_award_linearizable(junk).await.unwrap();
        let plain_before = agent.kv().get("cn/r/award");
        let refused = hub.commit_award(plan.clone()).await.err();
        let untouched = agent.kv().get("cn/r/award") == plain_before;
        let checked = hub.commit_award_linearizable_verified(&first, plan, "hub", resolve).await.err();
        agent.shutdown().await;
        assert!(matches!(&refused, Some(CommitmentRefusal::AwardNotWritten { standing: Some(a) }) if a.participant == "mallory"), "{refused:?}");
        assert!(untouched);
        assert!(matches!(checked, Some(CommitmentRefusal::UnprovenAwardHolds(_))), "{checked:?}");
    }

    /// **A later announcement says a later time, whatever the clock says**: whoever holds the first follows. Also when a member wrote over
    /// the first, and a time a member writes there moves nothing.
    #[tokio::test]
    async fn a_clock_set_back_does_not_strand_who_holds_the_last_announcement() {
        let (agent, hub, driver, keys, _first) = announced("1 crate").await;
        let resolve = |p: &str| keys.get(p).map(|k| k.verifying_key().to_bytes());
        let announce = |net: &ContractNet, terms: &str, now| net.announce_signed("c", terms, "any", 10, Some(&keys["hub"]), now).unwrap();
        let ahead = announce(&hub, "1 crate", 1_000_000);
        // Another handle of the declarer: it knows the standing one only.
        let restarted = ContractNet::new(Arc::clone(&agent), "hub");
        let second = announce(&restarted, "2 crates", 5_000);
        let followed = driver.announcement_since(&ahead, resolve).ok();
        let _ = agent.kv().set("cn/c", encode(&Announcement { announced_at_ms: u64::MAX, signature: None, ..second.clone() }));
        let third = announce(&restarted, "3 crates", 5_000);
        let on = driver.announcement_since(&second, resolve).ok();
        let fourth = announce(&restarted, "4 crates", 2_000_000);
        agent.shutdown().await;
        assert_eq!([second.announced_at_ms, third.announced_at_ms, fourth.announced_at_ms], [1_000_001, 1_000_002, 2_000_000]);
        assert_eq!((followed, on), (Some(second), Some(third)));
    }

    /// **What a declarer does when its key changes.** A directory that still gives the replaced key beside the new one reads everything it
    /// signed: such records stand, as elsewhere. One that gives the new key only, as after a theft, reads none, until the declarer
    /// signs the same records again. Their digests leave the signature out, so every offer and the award still answer.
    #[tokio::test]
    async fn a_declarer_whose_key_changed_signs_the_same_records_again() {
        let (agent, hub, driver, keys, first) = announced("1 crate").await;
        let fleet = hub.fleet_id().unwrap();
        let new = ed25519_dalek::SigningKey::from_bytes(&[77; 32]);
        let public = |k: &ed25519_dalek::SigningKey| k.verifying_key().to_bytes();
        let one = |p: &str| keys.get(p).map(public);
        let replaced = |p: &str| if p == "hub" { vec![public(&new), public(&keys["hub"])] } else { one(p).into_iter().collect() };
        let stolen = |p: &str| if p == "hub" { vec![public(&new)] } else { one(p).into_iter().collect() };
        let close = hub.close(&first, Some(&keys["hub"]), 10).unwrap();
        let award = hub.plan_award_verified(&first, AwardRule::LowestParticipant, 10, "hub", one).unwrap().signed(fleet, &keys["hub"]);
        hub.commit_award(award.clone()).await.unwrap();

        let stands = (hub.close_of_verified(&first, "hub", replaced), hub.award_of_verified(&first, "hub", replaced));
        let gone = (hub.close_of_verified(&first, "hub", stolen), hub.award_of_verified(&first, "hub", stolen));
        let again = first.clone().signed(fleet, &new);
        hub.announce_again(&again).unwrap();
        let closed = hub.reassert_close(&again, &close.clone().signed(fleet, &new)).unwrap();
        hub.award_again(&award.clone().signed(fleet, &new)).await.unwrap();
        // The driver that holds the copy under the old key is given the one that stands; a stripped copy gives it its own back.
        let held = driver.announcement_since(&first, stolen).ok();
        let _ = agent.kv().set("cn/r", encode(&Announcement { signature: None, ..first.clone() }));
        let stripped = driver.announcement_since(&again, stolen).ok();
        let back = (hub.close_of_verified(&again, "hub", stolen), hub.award_of_verified(&again, "hub", stolen));
        agent.shutdown().await;

        assert_eq!(stands, (Some(close.clone()), Some(award.clone())), "a replaced key's records stand");
        assert_eq!(gone, (None, None));
        assert_eq!((again.sha256(), closed.sha256() != close.sha256()), (first.sha256(), true));
        assert_eq!((held, stripped, back.0), (Some(again.clone()), Some(again), Some(closed)));
        assert_eq!(back.1.map(|a| (a.participant.clone(), a.canonical_bytes())), Some(("driver-a".to_string(), award.canonical_bytes())));
    }

    /// A close made without a key, then asked for with one, is the same decision signed, not a second count.
    #[tokio::test]
    async fn signing_a_close_that_was_made_unsigned_admits_no_later_offer() {
        let (agent, hub, _driver, keys, first) = announced("1 crate").await;
        let resolve = |p: &str| keys.get(p).map(|k| k.verifying_key().to_bytes());
        let unsigned = hub.close(&first, None, 10).unwrap();
        ContractNet::new(Arc::clone(&agent), "driver-0").offer("r", "late", 11).unwrap();
        let signed = hub.close(&first, Some(&keys["hub"]), 12).unwrap();
        let read = hub.close_of_verified(&first, "hub", resolve);
        agent.shutdown().await;
        assert_eq!((unsigned.offers.len(), signed.canonical_bytes()), (1, unsigned.canonical_bytes()));
        assert_eq!(read, Some(signed));
    }

    /// `r/award` is where the award of `r` lies: no requirement has a `/` in its name, or none.
    #[tokio::test]
    async fn a_name_that_is_a_path_is_refused() {
        let (agent, hub, _driver, _keys, first) = announced("1 crate").await;
        for name in ["r/award", "/", ""] {
            let refused = hub.announce(name, "t", "c", 10, 1).err();
            assert!(matches!(&refused, Some(CommitmentRefusal::Name(n)) if n == name), "{refused:?}");
            let again = hub.announce_again(&Announcement { requirement: name.into(), ..first.clone() }).err();
            assert!(matches!(again, Some(CommitmentRefusal::Name(_))), "{again:?}");
        }
        let award = Award { requirement: "r/award".into(), announcement_sha256: String::new(), participant: "p".into(), declarer: "hub".into(), offer_hlc: 0, awarded_at_ms: 0, operation_id: "x".into(), close_sha256: String::new(), signature: None };
        let plain = hub.commit_award(award.clone()).await.err();
        let slot = hub.commit_award_linearizable(award).await.err();
        let nothing = agent.kv().get("cn/r/award").is_none() && agent.kv().get("cn/r/award/award").is_none();
        agent.shutdown().await;
        assert!(matches!((plain, slot), (Some(CommitmentRefusal::Name(_)), Some(CommitmentRefusal::Name(_)))) && nothing);
    }

    /// **`Ok` is said of what a reader finds after the write.** While the award waits for its receipt a member takes the consensus slot, or
    /// writes over the plain key.
    #[tokio::test]
    async fn an_award_overtaken_while_it_waits_for_its_receipt_is_not_reported_as_made() {
        for in_the_slot in [true, false] {
            let port = mycelium::test_util::alloc_port();
            let dir = std::env::temp_dir().join(format!("myc-cn-between-{port}"));
            let _ = std::fs::remove_dir_all(&dir);
            let mut cfg = GossipConfig::default();
            cfg.bind_port = port;
            let mut tls = mycelium::config::TlsConfig::default();
            tls.auto_cert_dir = dir.join("tls");
            cfg.tls = Some(tls);
            let mut persistence = mycelium::config::PersistenceConfig::new(dir.join("data"));
            persistence.sync_mode = mycelium::config::SyncMode::Flush;
            cfg.persistence = Some(persistence);
            let agent = Arc::new(GossipAgent::new(NodeId::new("127.0.0.1", port).unwrap(), cfg));
            agent.start().await.unwrap();
            let keys = keys_for(&[("hub", 91), ("driver-a", 92)]);
            let hub = ContractNet::new(Arc::clone(&agent), "hub");
            let first = hub.announce_signed("r", "1 crate", "any", 10, Some(&keys["hub"]), 1).unwrap();
            ContractNet::new(Arc::clone(&agent), "driver-a").offer_signed(&first, "2 km", Some(&keys["driver-a"]), 2).unwrap();
            hub.close(&first, Some(&keys["hub"]), 10).unwrap();
            let plan = hub.plan_award("r", AwardRule::LowestParticipant, 10).unwrap().signed(hub.fleet_id().unwrap(), &keys["hub"]);
            let theirs = Award { participant: "mallory".into(), signature: None, ..plan.clone() };
            let mut commit = Box::pin(hub.commit_award(plan));
            let waiting = std::future::poll_fn(|cx| std::task::Poll::Ready(std::future::Future::poll(commit.as_mut(), cx).is_pending())).await;
            if in_the_slot {
                ContractNet::new(Arc::clone(&agent), "mallory").commit_award_linearizable(theirs).await.unwrap();
            } else {
                let _ = agent.kv().set("cn/r/award", encode(&theirs));
            }
            let got = commit.await.err();
            agent.shutdown().await;
            let _ = std::fs::remove_dir_all(&dir);
            assert!(waiting, "the premise: written, and waiting for the disk");
            assert!(matches!(&got, Some(CommitmentRefusal::AwardNotWritten { standing: Some(a) }) if a.participant == "mallory"), "{in_the_slot} {got:?}");
        }
    }

    /// The same award without its signature does not take the signed one's place, from the handle that made it or from another.
    #[tokio::test]
    async fn an_award_does_not_lose_its_signature() {
        let (agent, hub, _driver, keys, first) = announced("1 crate").await;
        let resolve = |p: &str| keys.get(p).map(|k| k.verifying_key().to_bytes());
        hub.close(&first, Some(&keys["hub"]), 10).unwrap();
        let plan = hub.plan_award_verified(&first, AwardRule::LowestParticipant, 10, "hub", resolve).unwrap();
        let signed = plan.clone().signed(hub.fleet_id().unwrap(), &keys["hub"]);
        hub.commit_award(signed.clone()).await.unwrap();
        let refused = [
            hub.commit_award(plan.clone()).await.err(),
            hub.award_again(&plan).await.err(),
            ContractNet::new(Arc::clone(&agent), "hub").commit_award(plan).await.err(),
        ];
        let read = hub.award_of_verified(&first, "hub", resolve);
        // Hidden, it is still the handle's, and signed.
        let _ = agent.kv().delete("cn/r/award");
        let from_memory = hub.commit_award(Award { signature: None, ..signed.clone() }).await.err();
        agent.shutdown().await;
        for r in refused.into_iter().chain([from_memory]) {
            assert!(matches!(&r, Some(CommitmentRefusal::AlreadyAwarded(a)) if **a == signed), "{r:?}");
        }
        assert_eq!(read, Some(signed));
    }

    /// **What a member can still do when every signature is checked**, pinned so that closing one is seen (the crate doc's list).
    /// Overwriting the head stops new offers and closes, by name, and hides no award from whoever holds the announcement.
    /// Putting back an older signed announcement deceives a caller that never saw the newer; one that holds it is told. Deleting an
    /// offer a close names removes it from the candidates. An award written over is chosen anew by a declarer that restarted without it, and
    /// a consensus slot taken first spends the name.
    #[tokio::test]
    async fn what_a_member_can_still_do_when_every_signature_is_checked() {
        let (agent, hub, driver, keys, first) = announced("1 crate").await;
        let resolve = |p: &str| keys.get(p).map(|k| k.verifying_key().to_bytes());
        let fleet = hub.fleet_id().unwrap();
        hub.close(&first, Some(&keys["hub"]), 10).expect("closes");
        let plan = hub.plan_award_verified(&first, AwardRule::LowestParticipant, 10, "hub", resolve).expect("plans").signed(fleet, &keys["hub"]);
        let awarded = hub.commit_award(plan).await.expect("commits").award;

        // 1. The head, overwritten and then deleted.
        let rewritten = Announcement { terms: "90 crates".into(), ..first.clone() };
        let _ = agent.kv().set("cn/r", encode(&rewritten));
        let offer_refused = driver.offer_signed(&first, "2 km", Some(&keys["driver-a"]), 11).err();
        let settled = hub.award_of_verified(&first, "hub", resolve);
        let _ = agent.kv().delete("cn/r");
        let gone = hub.announcement_since(&first, resolve).err();
        let still_settled = hub.award_of_verified(&first, "hub", resolve);

        // 2. An older announcement put back over a newer one.
        let second = hub.announce_signed("r", "9 crates", "any", 20, Some(&keys["hub"]), 12).expect("announced");
        let followed = hub.announcement_since(&first, resolve).ok();
        let unmoved = hub.announcement_since(&second, resolve).ok();
        let _ = agent.kv().set("cn/r", encode(&first));
        let newcomer = hub.announcement_of_verified("r", "hub", resolve);
        let holder = hub.announcement_since(&second, resolve).err();
        // One that claims to be later and is not signed moves nobody.
        let _ = agent.kv().set("cn/r", encode(&Announcement { announced_at_ms: u64::MAX, signature: None, ..first.clone() }));
        let unsigned_later = hub.announcement_since(&second, resolve).err();

        // 3. A named offer, deleted.
        hub.announce_again(&second).expect("put back");
        driver.offer_signed(&second, "9 km", Some(&keys["driver-a"]), 13).expect("offered");
        hub.close(&second, Some(&keys["hub"]), 20).expect("closes");
        let before = hub.plan_award_verified(&second, AwardRule::LowestParticipant, 20, "hub", resolve).map(|a| a.participant).ok();
        for (key, _) in agent.kv().scan_prefix("log/cn/r/offers/") {
            let _ = agent.kv().delete(key.as_ref());
        }
        let after = hub.plan_award_verified(&second, AwardRule::LowestParticipant, 20, "hub", resolve).err();

        // 4. The award, written over, with its offer deleted: a declarer that restarted and kept nothing chooses again.
        let third = hub.announce_signed("s", "1 crate", "any", 30, Some(&keys["hub"]), 21).expect("announced");
        for d in ["driver-a", "mallory"] {
            ContractNet::new(Arc::clone(&agent), d).offer_signed(&third, "x", Some(&keys[d]), 22).expect("offered");
        }
        hub.close(&third, Some(&keys["hub"]), 30).expect("closes");
        let work = |net: &ContractNet| net.plan_award_verified(&third, AwardRule::LowestParticipant, 30, "hub", resolve);
        let had = hub.commit_award(work(&hub).expect("plans").signed(fleet, &keys["hub"])).await.expect("commits").award;
        let _ = agent.kv().delete("cn/s/award");
        for (key, v) in agent.kv().scan_prefix("log/cn/s/offers/") {
            if decode::<Offer>(&v).is_some_and(|o| o.participant == had.participant) {
                let _ = agent.kv().delete(key.as_ref());
            }
        }
        let kept_nothing = work(&ContractNet::new(Arc::clone(&agent), "hub")).map(|a| a.participant).ok();
        let holds_it = work(&hub).err();

        // 5. The consensus slot, taken: the name is spent, on either path, and says so.
        let mallorys = Award { participant: "mallory".into(), signature: None, ..had.clone() };
        ContractNet::new(Arc::clone(&agent), "mallory").commit_award_linearizable(mallorys).await.expect("any member can propose");
        let spent = (hub.award_again(&had).await.err(), hub.commit_award_linearizable_verified(&third, had.clone(), "hub", resolve).await.err());
        agent.shutdown().await;

        assert_eq!((had.participant.as_str(), kept_nothing.as_deref()), ("driver-a", Some("mallory")), "the work, given twice");
        assert!(matches!(holds_it, Some(CommitmentRefusal::AlreadyAwarded(_))), "{holds_it:?}");
        assert!(matches!(spent, (Some(CommitmentRefusal::AwardNotWritten { .. }), Some(CommitmentRefusal::UnprovenAwardHolds(_)))), "{spent:?}");

        assert!(matches!(offer_refused, Some(CommitmentRefusal::HeadDiffers { head: Some(_), older: false })), "{offer_refused:?}");
        assert!(matches!(gone, Some(CommitmentRefusal::HeadDiffers { head: None, .. })), "{gone:?}");
        assert_eq!((&settled, &still_settled), (&Some(awarded.clone()), &Some(awarded)), "the award, with the head overwritten and deleted");
        assert_eq!((followed, unmoved), (Some(second.clone()), Some(second)), "a caller follows the declarer's later one, and stays there");
        assert_eq!(newcomer, Some(first), "the declarer did sign it");
        assert!(matches!(holder, Some(CommitmentRefusal::HeadDiffers { older: true, .. })), "{holder:?}");
        assert!(holder.unwrap().to_string().contains("differs from the announcement you hold: an older one"));
        assert!(matches!(unsigned_later, Some(CommitmentRefusal::HeadDiffers { older: false, .. })), "{unsigned_later:?}");
        assert_eq!(before.as_deref(), Some("driver-a"));
        assert!(matches!(after, Some(CommitmentRefusal::NoOffers)), "{after:?}");
    }

    /// An award names a declarer, and a signed one proves it. The mirror of the offer case: the
    /// participant checks who accepted, not merely that something was written at the award key.
    #[tokio::test]
    async fn a_signed_award_proves_its_declarer_and_an_unsigned_one_proves_nothing() {
        use ed25519_dalek::SigningKey;
        let agent = live().await;
        let hub = ContractNet::new(Arc::clone(&agent), "hub");
        let d = ContractNet::new(Arc::clone(&agent), "driver-a");
        let hub_key = SigningKey::from_bytes(&[21u8; 32]);

        hub.announce("pickup-11", "1 crate", "pantry signs off", FAR_DEADLINE, 0).unwrap();
        d.offer("pickup-11", "2 km", 1);
        hub.close(&head(&hub, "pickup-11"), None, FAR_DEADLINE).unwrap();
        let plan = hub.plan_award("pickup-11", AwardRule::LowestParticipant, 10).expect("plans");
        assert!(!plan.is_signed(), "a planned award is unsigned until the declarer signs it");

        let fleet = hub.fleet_id().unwrap();
        let signed = plan.signed(fleet, &hub_key);
        assert!(verify_award(&signed, fleet, &hub_key.verifying_key().to_bytes()));
        assert!(!verify_award(&signed, fleet, &[9u8; 32]), "and not under another key");

        let awarded = hub.commit_award(signed.clone()).await.expect("commits");
        let read_back = hub.award_of("pickup-11").expect("the award is readable");
        assert!(
            verify_award(&read_back, fleet, &hub_key.verifying_key().to_bytes()),
            "the signature survives the write and the read — it covers the record, not the transport",
        );
        assert_eq!(read_back.operation_id, awarded.award.operation_id);

        // The unsigned award is still legal and still proves nothing, which is the honest pair.
        let unsigned = Award { signature: None, ..read_back };
        assert!(!unsigned.is_signed());
        assert!(!verify_award(&unsigned, fleet, &hub_key.verifying_key().to_bytes()), "unsigned never verifies");
        agent.shutdown().await;
    }

    /// Wall-clock ms — the clock the log's HLC reads (a test may read it directly; the crate does not).
    fn wall_now_ms() -> u64 {
        std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .map(|d| d.as_millis() as u64)
            .unwrap_or(0)
    }

    /// Row H: `award_of` reports only a record that names **this** requirement and its operation. A
    /// record at `cn/{r}/award` copied from another requirement's slot — any member can write the head —
    /// was reported as r's award, and blocked r's own award as `AlreadyAwarded`.
    #[tokio::test]
    async fn award_of_reports_only_a_record_that_names_this_requirement_and_its_operation() {
        let agent = live().await;
        let hub = ContractNet::new(Arc::clone(&agent), "hub");
        let d = ContractNet::new(Arc::clone(&agent), "driver-a");
        let now = wall_now_ms();
        hub.announce("r1", "1 crate", "any", now + 60_000, now).unwrap();
        hub.announce("r2", "2 crates", "any", now + 60_000, now).unwrap();
        d.offer("r1", "1 km", now).expect("announced");
        d.offer("r2", "2 km", now).expect("announced");
        hub.close(&head(&hub, "r1"), None, now + 60_000).unwrap();
        hub.close(&head(&hub, "r2"), None, now + 60_000).unwrap();
        let r1 = hub.award("r1", AwardRule::LowestParticipant, now).await.expect("r1 awarded").award;

        // r1's award, written at r2's slot by a member that can write the head.
        let _ = agent.kv().set("cn/r2/award", encode(&r1));
        assert!(hub.award_of("r2").is_none(), "a record naming r1 is not r2's award");
        let planned = hub.plan_award("r2", AwardRule::LowestParticipant, now).expect("r2 is not already awarded");
        assert_eq!(planned.requirement, "r2");
        agent.shutdown().await;
    }

    /// Row H: `award_of_verified` reports an award only when the declarer **the caller pins** signed it.
    /// A member that writes an award naming the declarer — unsigned, or signed under its own key — or
    /// naming itself as declarer under its own valid key, is not reported; the declarer's own signed
    /// award is. (Seen failing first as a missing method: the only read was the unverified one.)
    #[tokio::test]
    async fn award_of_verified_reports_no_award_the_pinned_declarer_did_not_sign() {
        use ed25519_dalek::SigningKey;
        let agent = live().await;
        let hub = ContractNet::new(Arc::clone(&agent), "hub");
        let mallory = ContractNet::new(Arc::clone(&agent), "mallory");
        let hub_key = SigningKey::from_bytes(&[31u8; 32]);
        let mallory_key = SigningKey::from_bytes(&[32u8; 32]);
        let directory: std::collections::HashMap<&str, [u8; 32]> =
            [("hub", hub_key.verifying_key().to_bytes()), ("mallory", mallory_key.verifying_key().to_bytes())]
                .into_iter()
                .collect();
        let resolve = |p: &str| directory.get(p).copied();
        let now = wall_now_ms();
        hub.announce_signed("r", "1 crate", "any", FAR_DEADLINE, Some(&hub_key), now).unwrap();
        mallory.offer("r", "0 km", now).expect("announced");
        let forged = |declarer: &str| Award {
            requirement: "r".into(),
            participant: "mallory".into(),
            declarer: declarer.into(),
            offer_hlc: 0,
            awarded_at_ms: now,
            operation_id: award_key("r"),
            close_sha256: String::new(),
            announcement_sha256: head(&hub, "r").sha256(),
            signature: None,
        };

        // Unsigned, naming the hub.
        mallory.commit_award(forged("hub")).await.expect("any member can write the head");
        assert!(hub.award_of("r").is_some(), "the unverified read reports it — unproven, as documented");
        assert!(hub.award_of_verified(&head(&hub, "r"), "hub", resolve).is_none(), "unsigned is unproven");
        // Signed by mallory, naming the hub: a valid signature under the wrong key.
        mallory.commit_award(forged("hub").signed(hub.fleet_id().unwrap(), &mallory_key)).await.expect("written");
        assert!(hub.award_of_verified(&head(&hub, "r"), "hub", resolve).is_none(), "the declarer's key is checked, not the writer's");
        // Signed by mallory, naming mallory: a valid signature by a party that did not announce r.
        mallory.commit_award(forged("mallory").signed(hub.fleet_id().unwrap(), &mallory_key)).await.expect("written");
        assert!(hub.award_of_verified(&head(&hub, "r"), "hub", resolve).is_none(), "the award's declarer must be the announcement's");
        // The hub's own, signed — and a directory without the hub's key still proves nothing.
        hub.commit_award(forged("hub").signed(hub.fleet_id().unwrap(), &hub_key)).await.expect("written");
        let proven = hub.award_of_verified(&head(&hub, "r"), "hub", resolve).expect("the announcer's signed award is reported");
        assert_eq!((proven.declarer.as_str(), proven.participant.as_str()), ("hub", "mallory"));
        assert!(hub.award_of_verified(&head(&hub, "r"), "hub", |_| None).is_none(), "a key we cannot find is not a key we may assume");
        agent.shutdown().await;
    }

    // ── #609's review, round 1 — each first written against 461da69f's API and seen failing there ──

    /// Review finding 1: the HLC in an offer's log key is a number the offerer writes — any member can
    /// `kv().set("log/cn/{r}/offers/{hlc}/{node}", …)` with a backdated segment. An offer that reached the
    /// stream after the requirement closed is not a candidate, whatever its key says.
    #[tokio::test]
    async fn a_backdated_log_key_does_not_make_a_late_offer_a_candidate() {
        let agent = live().await;
        let hub = ContractNet::new(Arc::clone(&agent), "hub");
        let honest = ContractNet::new(Arc::clone(&agent), "driver-b");
        let now = wall_now_ms();
        hub.announce("closed", "1 crate", "any", now + 60_000, now).unwrap();
        honest.offer("closed", "3 km", now).expect("announced");
        hub.close(&head(&hub, "closed"), None, now + 60_000).expect("the declarer closes at the deadline, naming the honest offer");
        let late = Offer { requirement: "closed".into(), announcement_sha256: head(&hub, "closed").sha256(), participant: "driver-a".into(), bid: "0 km".into(), offered_at_ms: 1, signature: None };
        let _ = agent.kv().set("log/cn/closed/offers/0000000000010000/mallory", encode(&late));
        let award = hub.plan_award("closed", AwardRule::LowestParticipant, now + 60_000).expect("the honest offer arrived in time");
        assert_eq!(award.participant, "driver-b", "the backdated offer reached the stream late and is not a candidate");
        agent.shutdown().await;
    }

    /// Review finding 3: a signed offer copied from another requirement's stream verified as a candidate
    /// there — its signature covers `requirement`, but nothing compared it. Same shape for reports and
    /// assessments.
    #[tokio::test]
    async fn an_offer_report_or_assessment_naming_another_requirement_is_not_read_as_this_ones() {
        use ed25519_dalek::SigningKey;
        let agent = live().await;
        let hub = ContractNet::new(Arc::clone(&agent), "hub");
        let a = ContractNet::new(Arc::clone(&agent), "driver-a");
        let key = SigningKey::from_bytes(&[41u8; 32]);
        let pk = key.verifying_key().to_bytes();
        let now = wall_now_ms();
        hub.announce("r1", "1 crate", "any", FAR_DEADLINE, now).unwrap();
        hub.announce("r2", "1 crate", "any", FAR_DEADLINE, now).unwrap();
        a.offer_signed(&head(&a, "r1"), "1 km", Some(&key), now).expect("announced");
        let r1_offer = a.offers("r1").pop().expect("r1 has the offer").1;
        agent.kv().append("cn/r2/offers", encode(&r1_offer));
        assert!(a.offers("r2").is_empty(), "r1's offer is not an offer on r2");
        assert!(hub.offers_verified(&head(&hub, "r2"), |_| Some(pk)).is_empty(), "nor a verified candidate there");
        let of_r1 = Award {
            requirement: "r1".into(), participant: "driver-a".into(), declarer: "hub".into(), offer_hlc: 0, awarded_at_ms: now,
            operation_id: award_key("r1"), close_sha256: String::new(), announcement_sha256: String::new(), signature: None,
        };
        a.report(&of_r1, Outcome::Fulfilled, None, now).expect("written");
        let r1_report = a.reports("r1").pop().expect("r1 has the report");
        agent.kv().append("cn/r2/reports", encode(&r1_report));
        assert!(a.reports("r2").is_empty(), "r1's report is not a report on r2");
        a.assess(&head(&a, "r1"), true, "ok", Some(&key), now).expect("signed");
        let r1_assessment = a.assessments("r1").pop().expect("r1 has the assessment");
        agent.kv().append("cn/r2/assessments", encode(&r1_assessment));
        assert!(a.assessments("r2").is_empty(), "r1's assessment is not an assessment of r2");
        agent.shutdown().await;
    }

    /// Review finding 4: `award_of_verified` read the declarer from the writable head `cn/{r}`, so it
    /// fell in two writes — overwrite the head's declarer, then sign the award with that key.
    #[tokio::test]
    async fn award_of_verified_checks_the_declarer_the_caller_pins_not_the_writable_head() {
        use ed25519_dalek::SigningKey;
        let agent = live().await;
        let hub = ContractNet::new(Arc::clone(&agent), "hub");
        let mallory = ContractNet::new(Arc::clone(&agent), "mallory");
        let hub_key = SigningKey::from_bytes(&[42u8; 32]);
        let mallory_key = SigningKey::from_bytes(&[43u8; 32]);
        let dir: std::collections::HashMap<&str, [u8; 32]> =
            [("hub", hub_key.verifying_key().to_bytes()), ("mallory", mallory_key.verifying_key().to_bytes())].into_iter().collect();
        let now = wall_now_ms();
        let genuine = hub.announce_signed("r", "1 crate", "any", FAR_DEADLINE, Some(&hub_key), now).unwrap();
        let theirs = mallory.announce_signed("r", "1 crate", "any", FAR_DEADLINE, Some(&mallory_key), now).unwrap(); // write 1: the head now names mallory
        let forged = Award {
            requirement: "r".into(), participant: "mallory".into(), declarer: "mallory".into(), offer_hlc: 0,
            awarded_at_ms: now, operation_id: award_key("r"), close_sha256: String::new(), announcement_sha256: theirs.sha256(), signature: None,
        }
        .signed(hub.fleet_id().unwrap(), &mallory_key);
        mallory.commit_award(forged).await.expect("write 2");
        assert!([&genuine, &theirs].into_iter().all(|a| hub.award_of_verified(a, "hub", |p| dir.get(p).copied()).is_none()), "the hub announced r; mallory's award is not proven");
        assert!(hub.award_of_verified(&theirs, "mallory", |p| dir.get(p).copied()).is_some(), "it proves only what it is: mallory's own");
        agent.shutdown().await;
    }

    /// Review finding 5: a committed record that names another requirement surfaced as
    /// `Encoding("superseded, but the committed award did not decode")` — it decodes; it is somebody else's.
    #[tokio::test]
    async fn a_slot_holding_another_requirements_award_says_so() {
        let agent = live().await;
        let hub = ContractNet::new(Arc::clone(&agent), "hub");
        let now = wall_now_ms();
        let r1 = Award {
            requirement: "r1".into(), participant: "driver-a".into(), declarer: "hub".into(), offer_hlc: 0,
            awarded_at_ms: now, operation_id: award_key("r1"), close_sha256: String::new(), announcement_sha256: String::new(), signature: None,
        };
        agent.consensus().exclusive_propose_receipt(&award_key("r2"), encode(&r1), ConsensusConfig::default()).await.expect("r1's award committed at r2's slot");
        let r2 = Award { requirement: "r2".into(), operation_id: award_key("r2"), ..r1 };
        let e = hub.commit_award_linearizable(r2).await.expect_err("the slot is taken");
        let said = e.to_string();
        assert!(!matches!(e, CommitmentRefusal::Encoding(_)), "it decoded; it is not an encoding failure: {said}");
        assert!(said.contains("r1"), "the refusal names what the slot holds: {said}");
        assert!(matches!(e, CommitmentRefusal::SlotHoldsAnotherRecord { ref requirement, .. } if requirement == "r1"));
        agent.shutdown().await;
    }

    /// Review round 1: an award before the requirement is closed is refused — the declarer has not yet
    /// said which offers arrived in time.
    #[tokio::test]
    async fn an_award_before_the_requirement_is_closed_is_refused() {
        let agent = live().await;
        let hub = ContractNet::new(Arc::clone(&agent), "hub");
        let d = ContractNet::new(Arc::clone(&agent), "driver-a");
        let now = wall_now_ms();
        hub.announce("open", "1 crate", "any", now + 60_000, now).unwrap();
        d.offer("open", "1 km", now).expect("announced");
        assert!(hub.plan_award("open", AwardRule::LowestParticipant, now).is_err(), "no award before the close");
        assert!(matches!(hub.plan_award("open", AwardRule::LowestParticipant, now), Err(CommitmentRefusal::NotClosed)));
        agent.shutdown().await;
    }

    /// Review round 1, findings 1, 4 and 5 on the checked path: `plan_award_verified` requires a close
    /// the pinned declarer signed, counts only verified offers the close names, and is not blocked by
    /// an unsigned award at the slot — where the unverified path is, as its doc says. A linearizable slot
    /// a forgery took is reported as `UnprovenAwardHolds`, not as the award.
    #[tokio::test]
    async fn the_checked_path_needs_a_signed_close_and_is_not_blocked_by_a_forged_award() {
        use ed25519_dalek::SigningKey;
        let agent = live().await;
        let hub = ContractNet::new(Arc::clone(&agent), "hub");
        let d = ContractNet::new(Arc::clone(&agent), "driver-b");
        let mallory = ContractNet::new(Arc::clone(&agent), "mallory");
        let hub_key = SigningKey::from_bytes(&[51u8; 32]);
        let d_key = SigningKey::from_bytes(&[52u8; 32]);
        let dir: std::collections::HashMap<&str, [u8; 32]> =
            [("hub", hub_key.verifying_key().to_bytes()), ("driver-b", d_key.verifying_key().to_bytes())].into_iter().collect();
        let resolve = |p: &str| dir.get(p).copied();
        let now = wall_now_ms();

        hub.announce_signed("p", "1 crate", "any", now, Some(&hub_key), now).unwrap();
        d.offer_signed(&head(&d, "p"), "2 km", Some(&d_key), now).expect("announced");
        // An unsigned close of this very announcement — a member's, or the declarer's without a key — is
        // not proof on this path, and it does not stop the declarer closing (no delete needed: round 2).
        let ann = hub.announcement("p").unwrap();
        forge_close(&agent, "p", serde_json::json!({
            "requirement": "p", "declarer": "hub", "deadline_ms": now, "announcement_sha256": ann.sha256(),
            "closed_at_ms": now, "offers": [],
        }));
        assert!(matches!(hub.plan_award_verified(&head(&hub, "p"), AwardRule::LowestParticipant, now, "hub", resolve), Err(CommitmentRefusal::CloseUnproven)));
        let close = hub.close(&head(&hub, "p"), Some(&hub_key), now).expect("the hub closes, signed");
        assert!(verify_close(&close, hub.fleet_id().unwrap(), &hub_key.verifying_key().to_bytes()));

        // A forged unsigned award at the slot: blocks the unverified path for good, not the checked one.
        let forged = Award {
            requirement: "p".into(), participant: "mallory".into(), declarer: "hub".into(), offer_hlc: 0,
            awarded_at_ms: now, operation_id: award_key("p"), close_sha256: String::new(), announcement_sha256: ann.sha256(), signature: None,
        };
        mallory.commit_award(forged.clone()).await.expect("any member can write the head");
        assert!(matches!(hub.plan_award("p", AwardRule::LowestParticipant, now), Err(CommitmentRefusal::AlreadyAwarded(_))),
            "the unverified path lets any member block an award — stated, not hidden");
        let plan = hub.plan_award_verified(&head(&hub, "p"), AwardRule::LowestParticipant, now, "hub", resolve).expect("the checked path plans");
        assert_eq!(plan.participant, "driver-b");
        hub.commit_award(plan.signed(hub.fleet_id().unwrap(), &hub_key)).await.expect("the plain commit overwrites the forgery");
        assert_eq!(hub.award_of_verified(&head(&hub, "p"), "hub", resolve).map(|a| a.participant), Some("driver-b".to_string()));

        // A linearizable slot a forgery took first stays taken, and says so.
        hub.announce_signed("q", "1 crate", "any", now, Some(&hub_key), now).unwrap();
        d.offer_signed(&head(&d, "q"), "2 km", Some(&d_key), now).expect("announced");
        hub.close(&head(&hub, "q"), Some(&hub_key), now).unwrap();
        let plan_q = hub.plan_award_verified(&head(&hub, "q"), AwardRule::LowestParticipant, now, "hub", resolve).unwrap().signed(hub.fleet_id().unwrap(), &hub_key);
        let forged_q = Award { requirement: "q".into(), operation_id: award_key("q"), announcement_sha256: head(&hub, "q").sha256(), ..forged };
        mallory.commit_award_linearizable(forged_q).await.expect("the forgery commits first");
        match hub.commit_award_linearizable_verified(&head(&hub, "q"), plan_q, "hub", resolve).await {
            Err(CommitmentRefusal::UnprovenAwardHolds(a)) => assert_eq!(a.participant, "mallory"),
            other => panic!("expected UnprovenAwardHolds, got {other:?}"),
        }
        agent.shutdown().await;
    }

    // ── #609's review, round 2 — each first written against 9d4da849's API and seen failing there ──

    /// Write a forged close where either head reads one: 9d4da849's single key `cn/{r}/close` and the
    /// per-requirement close stream `cn/{r}/closes`. Raw JSON, so the same body runs on both heads.
    fn forge_close(agent: &GossipAgent, requirement: &str, close: serde_json::Value) {
        let bytes = serde_json::to_vec(&close).unwrap();
        let _ = agent.kv().set(format!("cn/{requirement}/close").as_str(), bytes.clone());
        agent.kv().append(&format!("cn/{requirement}/closes"), bytes);
    }

    /// Overwrite every close a reader could find — the single key and each entry on the close stream.
    fn overwrite_closes(agent: &GossipAgent, requirement: &str, close: serde_json::Value) {
        let bytes = serde_json::to_vec(&close).unwrap();
        let _ = agent.kv().set(format!("cn/{requirement}/close").as_str(), bytes.clone());
        for (key, _) in agent.kv().scan_prefix(&format!("log/cn/{requirement}/closes/")) {
            let _ = agent.kv().set(key.as_ref(), bytes.clone());
        }
    }

    fn keys_for(names: &[(&'static str, u8)]) -> std::collections::HashMap<&'static str, ed25519_dalek::SigningKey> {
        names.iter().map(|(n, b)| (*n, ed25519_dalek::SigningKey::from_bytes(&[*b; 32]))).collect()
    }

    /// Round 2, N2: a member's unsigned close written first stopped the declarer from ever closing —
    /// `close()` answered `AlreadyClosed` from the unverified read, and the checked path was
    /// `CloseUnproven` for good.
    #[tokio::test]
    async fn a_forged_close_written_first_does_not_stop_the_declarers_signed_close() {
        let agent = live().await;
        let keys = keys_for(&[("hub", 61), ("driver-b", 62)]);
        let resolve = |p: &str| keys.get(p).map(|k| k.verifying_key().to_bytes());
        let hub = ContractNet::new(Arc::clone(&agent), "hub");
        let d = ContractNet::new(Arc::clone(&agent), "driver-b");
        let now = wall_now_ms();
        hub.announce_signed("n2", "1 crate", "any", now, Some(&keys["hub"]), now).unwrap();
        d.offer_signed(&head(&d, "n2"), "2 km", Some(&keys["driver-b"]), now).expect("announced");
        forge_close(&agent, "n2", serde_json::json!({
            "requirement": "n2", "declarer": "hub", "closed_at_ms": now, "deadline_ms": now, "offers": [],
        }));
        hub.close(&head(&hub, "n2"), Some(&keys["hub"]), now).expect("a forged close does not pre-empt the declarer's signed one");
        let plan = hub.plan_award_verified(&head(&hub, "n2"), AwardRule::LowestParticipant, now, "hub", resolve).expect("the checked path plans");
        assert_eq!(plan.participant, "driver-b");
        agent.shutdown().await;
    }

    /// Round 2, N3: an overwrite of the declarer's genuine close left the checked path `CloseUnproven`
    /// and re-closing `AlreadyClosed` — permanent. At worst it must be recoverable by closing again.
    #[tokio::test]
    async fn an_overwritten_close_is_recovered_by_the_declarer_closing_again() {
        let agent = live().await;
        let keys = keys_for(&[("hub", 63), ("driver-b", 64)]);
        let resolve = |p: &str| keys.get(p).map(|k| k.verifying_key().to_bytes());
        let hub = ContractNet::new(Arc::clone(&agent), "hub");
        let d = ContractNet::new(Arc::clone(&agent), "driver-b");
        let now = wall_now_ms();
        hub.announce_signed("n3", "1 crate", "any", now, Some(&keys["hub"]), now).unwrap();
        d.offer_signed(&head(&d, "n3"), "2 km", Some(&keys["driver-b"]), now).expect("announced");
        hub.close(&head(&hub, "n3"), Some(&keys["hub"]), now).expect("closes");
        overwrite_closes(&agent, "n3", serde_json::json!({
            "requirement": "n3", "declarer": "hub", "closed_at_ms": now, "deadline_ms": now, "offers": [],
        }));
        hub.close(&head(&hub, "n3"), Some(&keys["hub"]), now).expect("the declarer closes again: an overwrite is recoverable");
        let plan = hub.plan_award_verified(&head(&hub, "n3"), AwardRule::LowestParticipant, now, "hub", resolve).expect("the checked path plans");
        assert_eq!(plan.participant, "driver-b");
        agent.shutdown().await;
    }

    /// Round 2, N1 — **what it proves, and only that:** on the unverified path a forged close dated
    /// *before* the deadline, or one naming another declarer, is refused (`plan_award_from` checked
    /// neither). It does **not** prove the unverified path unsteerable: a forger that dates its unsigned
    /// close at the deadline itself (or later) and names the announcement's declarer passes `close_of` and
    /// still steers that path — steerable by design, as its docs say.
    #[tokio::test]
    async fn on_the_unverified_path_a_close_dated_before_the_deadline_or_naming_another_declarer_is_refused() {
        let agent = live().await;
        let hub = ContractNet::new(Arc::clone(&agent), "hub");
        let mallory = ContractNet::new(Arc::clone(&agent), "a-mallory");
        let now = wall_now_ms();
        hub.announce("n1", "1 crate", "any", now + 60_000, now).unwrap();
        mallory.offer("n1", "0 km", now).expect("announced");
        let (hlc, offer) = mallory.offers("n1").pop().expect("mallory's offer");
        let named = ClosedOffer::of(hlc, &offer);
        // Each forgery binds the real announcement (added after the 9d4da849 run, whose decoder ignores the
        // field), so what refuses it is the check under test and not a binding mismatch.
        let digest = hub.announcement("n1").unwrap().sha256();
        forge_close(&agent, "n1", serde_json::json!({
            "requirement": "n1", "declarer": "hub", "closed_at_ms": now, "deadline_ms": now + 60_000,
            "announcement_sha256": digest, "offers": [named.clone()],
        }));
        assert!(hub.plan_award("n1", AwardRule::LowestParticipant, now).is_err(), "a close before the deadline is not a close");
        forge_close(&agent, "n1", serde_json::json!({
            "requirement": "n1", "declarer": "a-mallory", "closed_at_ms": now + 60_000, "deadline_ms": now + 60_000,
            "announcement_sha256": digest, "offers": [named],
        }));
        assert!(hub.plan_award("n1", AwardRule::LowestParticipant, now + 60_000).is_err(), "a close by another declarer is not a close");
        assert!(matches!(hub.plan_award("n1", AwardRule::LowestParticipant, now + 60_000), Err(CommitmentRefusal::NotClosed)));
        agent.shutdown().await;
    }

    /// Round 2: an oversize close answered `Ok` and wrote nothing (`kv().set`'s refusal was discarded);
    /// every plan was then `NotClosed`. It is refused by name, before anything is written.
    #[tokio::test]
    async fn an_oversize_close_is_refused_by_name_not_reported_as_written() {
        let agent = live().await;
        let hub = ContractNet::new(Arc::clone(&agent), "hub");
        let now = wall_now_ms();
        hub.announce("big", "1 crate", "any", now, now).unwrap();
        let offer = Offer { requirement: "big".into(), announcement_sha256: head(&hub, "big").sha256(), participant: "d".into(), bid: String::new(), offered_at_ms: now, signature: None };
        let encoded = encode(&offer);
        for _ in 0..115_000 {
            agent.kv().append("cn/big/offers", encoded.clone());
        }
        let result = hub.close(&head(&hub, "big"), None, now);
        let said = result.as_ref().err().map(|e| e.to_string()).unwrap_or_default();
        assert!(result.is_err(), "a close that cannot be written is not Ok");
        assert!(said.contains("too large"), "refused by name: {said}");
        assert!(matches!(result, Err(CommitmentRefusal::CloseTooLarge { .. })));
        assert!(hub.closes("big").is_empty(), "nothing was written");
        agent.shutdown().await;
    }

    /// Round 2, finding 5: an award records the close it was chosen from, and a close binds the
    /// announcement it closes — a close of an earlier announcement under the same name is not a close of
    /// the current one. (New API: no head before round 2 had either field.)
    #[tokio::test]
    async fn an_award_names_its_close_and_a_close_binds_its_announcement() {
        let agent = live().await;
        let hub = ContractNet::new(Arc::clone(&agent), "hub");
        let d = ContractNet::new(Arc::clone(&agent), "driver-a");
        let key = ed25519_dalek::SigningKey::from_bytes(&[71u8; 32]);
        let now = wall_now_ms();
        hub.announce_signed("x", "1 crate", "any", now, Some(&key), now).unwrap();
        d.offer("x", "1 km", now).expect("announced");
        let close = hub.close(&head(&hub, "x"), Some(&key), now).expect("closes");
        assert_eq!((close.deadline_ms, close.announcement_sha256.clone()), (now, hub.announcement("x").unwrap().sha256()));
        let award = hub.plan_award("x", AwardRule::LowestParticipant, now).expect("plans");
        assert_eq!(award.close_sha256, close.sha256(), "the award names the close it was chosen from");

        hub.announce_signed("x", "2 crates", "any", now, Some(&key), now + 1).unwrap(); // re-announced: new terms, same name
        assert!(matches!(hub.plan_award("x", AwardRule::LowestParticipant, now), Err(CommitmentRefusal::NotClosed)),
            "the earlier close does not close the new announcement");
        hub.close(&head(&hub, "x"), Some(&key), now).expect("the new announcement is closed afresh");
        agent.shutdown().await;
    }

    // ── #609's review, round 3 — each first written against d90c2d51's API and seen failing there ──

    /// Round 3, finding 1: recovery from an overwrite must re-assert the declarer's original decision.
    /// The hub closes naming driver-a; a late signed offer arrives; every close is overwritten; the hub
    /// closes again. A re-close that recomputed from everything held now named the late offer, and the
    /// checked path awarded it.
    #[tokio::test]
    async fn a_reclose_after_an_overwrite_never_admits_an_offer_the_first_close_did_not() {
        let agent = live().await;
        let keys = keys_for(&[("hub", 81), ("driver-a", 82), ("a-mallory", 83)]);
        let resolve = |p: &str| keys.get(p).map(|k| k.verifying_key().to_bytes());
        let hub = ContractNet::new(Arc::clone(&agent), "hub");
        let a = ContractNet::new(Arc::clone(&agent), "driver-a");
        let mallory = ContractNet::new(Arc::clone(&agent), "a-mallory");
        let now = wall_now_ms();
        hub.announce_signed("rc", "1 crate", "any", now, Some(&keys["hub"]), now).unwrap();
        a.offer_signed(&head(&a, "rc"), "2 km", Some(&keys["driver-a"]), now).expect("announced");
        hub.close(&head(&hub, "rc"), Some(&keys["hub"]), now).expect("closes naming driver-a");
        mallory.offer_signed(&head(&mallory, "rc"), "0 km", Some(&keys["a-mallory"]), now).expect("a late offer, signed");
        overwrite_closes(&agent, "rc", serde_json::json!({ "requirement": "rc", "declarer": "hub", "offers": [] }));
        let _ = hub.close(&head(&hub, "rc"), Some(&keys["hub"]), now + 1);
        let plan = hub.plan_award_verified(&head(&hub, "rc"), AwardRule::LowestParticipant, now + 1, "hub", resolve).expect("plans");
        assert_eq!(plan.participant, "driver-a", "the late offer was never in the hub's decision");
        agent.shutdown().await;
    }

    /// Round 3, finding 2: with two signed closes on the stream, which counts was chosen by stream key —
    /// a key any member writes. C1 decides driver-a; a second signed close C2 (naming a later offer too)
    /// is planted at a backdated key; the checked plan must still answer driver-a, from C1.
    #[tokio::test]
    async fn a_second_signed_close_at_a_backdated_key_does_not_change_the_award() {
        let agent = live().await;
        let keys = keys_for(&[("hub", 84), ("driver-a", 85), ("a-mallory", 86)]);
        let resolve = |p: &str| keys.get(p).map(|k| k.verifying_key().to_bytes());
        let hub = ContractNet::new(Arc::clone(&agent), "hub");
        let a = ContractNet::new(Arc::clone(&agent), "driver-a");
        let mallory = ContractNet::new(Arc::clone(&agent), "a-mallory");
        let now = wall_now_ms();
        hub.announce_signed("newb", "1 crate", "any", now, Some(&keys["hub"]), now).unwrap();
        a.offer_signed(&head(&a, "newb"), "2 km", Some(&keys["driver-a"]), now).expect("announced");
        let c1 = hub.close(&head(&hub, "newb"), Some(&keys["hub"]), now).expect("C1");
        let first = hub.plan_award_verified(&head(&hub, "newb"), AwardRule::LowestParticipant, now, "hub", resolve).expect("plans under C1");
        assert_eq!(first.participant, "driver-a");

        mallory.offer_signed(&head(&mallory, "newb"), "0 km", Some(&keys["a-mallory"]), now).expect("a later offer");
        let c2 = Close {
            closed_at_ms: now + 5_000,
            offers: hub.offers("newb").iter().map(|(h, o)| ClosedOffer::of(*h, o)).collect(),
            signature: None,
            ..c1.clone()
        }
        .signed(hub.fleet_id().unwrap(), &keys["hub"]);
        let _ = agent.kv().set("log/cn/newb/closes/0000000000010000/backdated", encode(&c2));

        let again = hub.plan_award_verified(&head(&hub, "newb"), AwardRule::LowestParticipant, now, "hub", resolve).expect("plans");
        assert_eq!(again.participant, "driver-a", "the award planned under C1 is the award every later plan computes");
        assert_eq!(again.close_sha256, c1.sha256(), "and it names C1");
        agent.shutdown().await;
    }

    /// Round 3: a declarer that restarted (a fresh handle, no memory of its close) recovers an overwritten
    /// close by re-asserting the close it kept — the same decision, never a new one. A close of another
    /// announcement is refused by name. (New API: no head before round 3 had `reassert_close`.)
    #[tokio::test]
    async fn a_restarted_declarer_reasserts_the_close_it_kept() {
        let agent = live().await;
        let keys = keys_for(&[("hub", 87), ("driver-a", 88), ("a-mallory", 89)]);
        let resolve = |p: &str| keys.get(p).map(|k| k.verifying_key().to_bytes());
        let hub = ContractNet::new(Arc::clone(&agent), "hub");
        let a = ContractNet::new(Arc::clone(&agent), "driver-a");
        let mallory = ContractNet::new(Arc::clone(&agent), "a-mallory");
        let now = wall_now_ms();
        hub.announce_signed("rs", "1 crate", "any", now, Some(&keys["hub"]), now).unwrap();
        a.offer_signed(&head(&a, "rs"), "2 km", Some(&keys["driver-a"]), now).expect("announced");
        let kept = hub.close(&head(&hub, "rs"), Some(&keys["hub"]), now).expect("closes; the caller keeps this");
        mallory.offer_signed(&head(&mallory, "rs"), "0 km", Some(&keys["a-mallory"]), now).expect("a late offer");
        overwrite_closes(&agent, "rs", serde_json::json!({ "requirement": "rs" }));

        let restarted = ContractNet::new(Arc::clone(&agent), "hub");
        assert_eq!(restarted.reassert_close(&head(&hub, "rs"), &kept).expect("re-asserted"), kept, "byte for byte");
        let plan = restarted.plan_award_verified(&head(&restarted, "rs"), AwardRule::LowestParticipant, now, "hub", resolve).expect("plans");
        assert_eq!((plan.participant.as_str(), plan.close_sha256.clone()), ("driver-a", kept.sha256()));

        hub.announce_signed("rs", "2 crates", "any", now, Some(&keys["hub"]), now + 1).unwrap(); // a new announcement under the same name
        assert!(matches!(restarted.reassert_close(&head(&hub, "rs"), &kept), Err(CommitmentRefusal::CloseNotForThisAnnouncement)));
        assert!(matches!(mallory.reassert_close(&head(&hub, "rs"), &kept), Err(CommitmentRefusal::NotTheDeclarer { .. })));
        agent.shutdown().await;
    }
}
