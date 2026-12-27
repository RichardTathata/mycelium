//! **Whether an audit record counts, and what for** (`docs/operations/audit.md`). A signature shows which key signed a record.
//! It does not show when: whoever holds a key, a thief too, can write any date. So a record counts by what it is linked under:
//!
//! - a record or checkpoint of its stream **under the node's current key**: the node itself stands by what is linked under it;
//! - a point **this reader saw** in the stream while the key was good, with the time it saw it ([`Chain`]).
//!
//! Three things are kept for that, in a journal of their own (`audit/history.journal`, with `[persistence]`), apart from the head
//! journal: the certificate of each key that signed a record held here, from when a CA this node trusted then showed it genuine; the
//! points seen; and the checkpoints this node made itself, which alone are what it prunes to.
//!
//! **An old CA.** A certificate is judged as of its own issue, under the CAs this node trusts now, or because this node judged it
//! genuine before and kept it. So the history signed under a CA that was dropped stays readable where it was read before, and that
//! CA, whoever holds its key, makes nothing new count: neither a certificate this node had not seen, nor anything as a current key.

use super::audit_witness::{Notes, WitnessNote};
use super::audit::{AuditRecord, SignedAuditCheckpoint, SignedAuditRecord};
use super::TaskCtx;
use crate::node_id::NodeId;
use mycelium_core::removal::KeyEnd;
use mycelium_core::sig::PublicKey;
use mycelium_core::tls::node_record::NodeRecord;
use serde::{Deserialize, Serialize};
use std::collections::{HashMap, HashSet};
use std::sync::{Arc, Mutex};

/// How much earlier than a stated theft this node must have seen a point for it to count: clocks differ.
pub(crate) const THEFT_MARGIN_MS: u64 = 300_000;
/// The most chains of one stream this node remembers points of, and as many whose records are gone.
const MAX_CHAINS: usize = 8;
/// The most points of one chain it remembers: close together near now, further apart the older they are.
const MAX_POINTS: usize = 16;
/// The most certificates judged that this node remembers the verdict of.
const VERDICTS_MAX: usize = 4_096;
/// How often a node looks at the streams it holds.
pub(crate) const LOOK_EVERY: std::time::Duration = std::time::Duration::from_secs(600);

/// How long after its start it looks for the first time, so that it knows the notes there are.
const FIRST_LOOK: std::time::Duration = std::time::Duration::from_secs(5);

const STREAM: &str = "audit/history";

// ── What a reader is told ───────────────────────────────────────────────────────────────────

/// What a record's standing rests on.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
#[non_exhaustive]
pub enum AuditBasis {
    /// The node's current key signed it.
    CurrentKey,
    /// A record or checkpoint under the node's current key is linked on top of it.
    LinkedByCurrentKey,
    /// This node saw it in the stream, linked under a key that was good then, at this time (Unix ms, by its own clock).
    SeenHere { at_ms: u64 },
    /// This many other nodes say that they saw it in the stream, the first of them at this time (Unix ms, by its own clock), and the
    /// note of each stands in its own stream ([`audit_witness`](super::audit_witness)). It is their word: who they are is part of the answer
    /// ([`GossipAgent::audit_notes`](super::GossipAgent::audit_notes)).
    Witnessed { witnesses: u32, at_ms: u64 },
    /// The key that signed it was stolen since, and the node's newer key links it: **the node's own word**, given after the
    /// theft. It is worth nothing if the thief had the node and not only its key.
    OwnWord,
}

/// Why a record does not count.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
#[non_exhaustive]
pub enum AuditDoubt {
    /// No key of any certificate here that names the stream's owner signed it, or it is another node's record.
    NotSigned,
    /// It is signed, and this node cannot check by whom: the key's certificate is under a CA this node does not trust, and was not seen
    /// while it did. An earlier CA of the fleet is one such, for a node that came after it. **Neither genuine nor forged**: anybody can
    /// make a CA and a certificate with this node's name in it.
    SignerUnknown,
    /// A key of the node signed it, and it is linked under nothing that stands: whoever has kept that key can have made it at
    /// any time.
    NotLinked,
    /// It is dated after its key was retired, or after the time from which it was called stolen.
    AfterKeyEnded,
    /// Its key was stolen, and nothing shows that it was there before.
    KeyStolen,
}

/// What is known of the key that signed a record.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
#[non_exhaustive]
pub enum AuditKeyState {
    /// The node's current key.
    Current,
    /// A key of the node that is no longer its current one: replaced, or its certificate has ended.
    Past,
    /// The node retired it.
    Retired,
    /// The node, or its CA, called it stolen.
    Stolen,
}

/// **Whether one audit record counts, and on what basis.** There is no plain yes: a record under a key that has ended counts for
/// as much as what links it.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
#[non_exhaustive]
pub enum AuditStanding {
    Attested { basis: AuditBasis, key: AuditKeyState },
    Unattested(AuditDoubt),
    /// Two branches of the stream both have support from here on: the node signed two histories, or somebody with its key did.
    /// Neither is chosen.
    Conflict,
}

impl AuditStanding {
    /// Whether it counts, on whatever basis: the basis is what says for how much.
    pub fn is_attested(&self) -> bool {
        matches!(self, Self::Attested { .. })
    }

    /// The name a route and a log give it.
    pub fn name(&self) -> &'static str {
        match self {
            Self::Attested { .. } => "attested",
            Self::Unattested(_) => "unattested",
            Self::Conflict => "conflict",
        }
    }

    /// The basis, or the reason, by name.
    pub fn basis(&self) -> &'static str {
        match self {
            Self::Attested { basis: AuditBasis::CurrentKey, .. } => "current_key",
            Self::Attested { basis: AuditBasis::LinkedByCurrentKey, .. } => "linked_by_current_key",
            Self::Attested { basis: AuditBasis::SeenHere { .. }, .. } => "seen_here",
            Self::Attested { basis: AuditBasis::Witnessed { .. }, .. } => "witnessed",
            Self::Attested { basis: AuditBasis::OwnWord, .. } => "own_word",
            Self::Unattested(AuditDoubt::NotSigned) => "not_signed",
            Self::Unattested(AuditDoubt::SignerUnknown) => "signer_unknown",
            Self::Unattested(AuditDoubt::NotLinked) => "not_linked",
            Self::Unattested(AuditDoubt::AfterKeyEnded) => "after_key_ended",
            Self::Unattested(AuditDoubt::KeyStolen) => "key_stolen",
            Self::Conflict => "two_branches",
        }
    }

    /// The basis or the reason in a sentence.
    pub fn explain(&self) -> &'static str {
        match self {
            Self::Attested { basis: AuditBasis::CurrentKey, .. } => "signed by the node's current key",
            Self::Attested { basis: AuditBasis::LinkedByCurrentKey, .. } => "a record or checkpoint under the node's current key is linked on top of it",
            Self::Attested { basis: AuditBasis::SeenHere { .. }, .. } => "this node saw it in the stream while its key was good",
            Self::Attested { basis: AuditBasis::Witnessed { .. }, .. } => "other nodes say that they saw it in the stream while its key was good",
            Self::Attested { basis: AuditBasis::OwnWord, .. } => "its key was stolen since, and only the node's own newer key vouches for it",
            Self::Unattested(AuditDoubt::NotSigned) => "no key certified for this node signed it",
            Self::Unattested(AuditDoubt::SignerUnknown) => {
                "it is signed, and this node cannot check by whom: the certificate of the key is under a CA this node does not trust, an earlier CA of the fleet perhaps"
            }
            Self::Unattested(AuditDoubt::NotLinked) => "an older key of the node signed it, and nothing shows that it did so while the key was good",
            Self::Unattested(AuditDoubt::AfterKeyEnded) => "it is dated after its key was retired, or after the time from which it was called stolen",
            Self::Unattested(AuditDoubt::KeyStolen) => "its key was stolen, and nothing shows that it was there before",
            Self::Conflict => "from here on two branches of the stream both have support",
        }
    }

    /// The signing key's state by name; `None` where the record does not count.
    pub fn key(&self) -> Option<&'static str> {
        match self {
            Self::Attested { key, .. } => Some(match key {
                AuditKeyState::Current => "current",
                AuditKeyState::Past => "past",
                AuditKeyState::Retired => "retired",
                AuditKeyState::Stolen => "stolen",
            }),
            _ => None,
        }
    }
}

/// A record with its standing.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct JudgedRecord {
    pub signed: SignedAuditRecord,
    pub standing: AuditStanding,
}

// ── The keys of a stream ────────────────────────────────────────────────────────────────────

/// A key a node's history can be signed with.
#[derive(Clone)]
pub(crate) struct Signer {
    pub(crate) key: [u8; 32],
    /// Ed25519, for a record.
    ed25519: PublicKey,
    /// The pair, for a checkpoint.
    pair: PublicKey,
    /// Its certificate record.
    record: Arc<[u8]>,
    first_issued_ms: u64,
    ends_ms: u64,
    pub(crate) state: AuditKeyState,
    end: Option<KeyEnd>,
}

impl Signer {
    fn new(key: [u8; 32], ed25519: PublicKey, pair: PublicKey, record: Arc<[u8]>, first_issued_ms: u64, ends_ms: u64, end: Option<KeyEnd>) -> Self {
        let state = match end {
            Some(e) if e.stolen.is_some() => AuditKeyState::Stolen,
            Some(_) => AuditKeyState::Retired,
            None => AuditKeyState::Past,
        };
        Self { key, ed25519, pair, record, first_issued_ms, ends_ms, state, end }
    }

    /// Of two certificates of one key, the one that ends later, with the earlier first issue.
    fn merge(found: &mut HashMap<[u8; 32], Self>, one: Self) {
        found
            .entry(one.key)
            .and_modify(|had| {
                let first = had.first_issued_ms.min(one.first_issued_ms);
                if one.ends_ms > had.ends_ms {
                    *had = one.clone();
                }
                had.first_issued_ms = first;
            })
            .or_insert(one);
    }

    pub(crate) fn certificate(&self) -> &[u8] {
        &self.record
    }

    pub(crate) fn ed25519(&self) -> &PublicKey {
        &self.ed25519
    }

    pub(crate) fn first_issued_ms(&self) -> u64 {
        self.first_issued_ms
    }

    pub(crate) fn stolen_since_ms(&self) -> Option<u64> {
        self.end.and_then(|e| e.stolen).map(mycelium_core::hlc::physical_ms)
    }

    /// Whether `r` can be this node's own, for a node that takes up its own stream at a start: always, but under a stolen key only up to
    /// the stated time, and no further than `seen`, the last record this node had seen of itself, where it remembers one.
    pub(crate) fn may_be_own(&self, r: &SignedAuditRecord, seen: Option<u64>) -> bool {
        self.end.is_none_or(|e| e.stolen.is_none() || (r.record.hlc <= e.cut_off && seen.is_none_or(|last| r.record.seq <= last)))
    }
}

/// The keys of `node` that can have signed its history, newest first.
pub(crate) struct Signers {
    fleet: mycelium_core::sig::FleetId,
    keys: Vec<Signer>,
    /// The keys of certificates that name the node and that no CA this node trusts made: they say of a record only that it cannot be
    /// checked here.
    unchecked: Vec<PublicKey>,
    /// What the last look found of the stream.
    known: Option<Arc<Checked>>,
}

/// Who signed a record.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Who {
    /// The key at this place among the signers.
    Key(usize),
    /// A key whose certificate this node cannot check.
    Unknown,
    Nobody,
}

/// **Who signed each record of a stream, as it was found once.** A signature takes some 70 µs to check, and a node looks at every stream it holds
/// every ten minutes. An entry is of the record and its signature together, so what is changed in either is checked again; and one that says
/// *nobody* or *unknown* holds only for the same set of keys, since the next certificate may be the missing one. 32 bytes a record.
#[derive(Default)]
pub(crate) struct Checked {
    /// The set of keys it was judged under.
    under: [u8; 32],
    keys: Vec<[u8; 32]>,
    /// In order of seq.
    at: Vec<(u64, [u8; 16], u16)>,
}

const NOBODY: u16 = u16::MAX;
const UNKNOWN: u16 = u16::MAX - 1;

impl Signers {
    /// Who signed each of `records`, by `known` where it has the answer, and the same for next time.
    fn who_signed(&self, node: &NodeId, records: &[SignedAuditRecord], hashes: &[[u8; 32]]) -> (Vec<Who>, Checked) {
        let mut set: Vec<&[u8]> = self.keys.iter().map(|k| &k.key[..]).chain(self.unchecked.iter().map(|k| k.as_bytes())).collect();
        set.sort_unstable();
        let under = mycelium_core::tls::sha256(&set.concat());
        let known = self.known.as_deref();
        let mut next = Checked { under, keys: self.keys.iter().map(|k| k.key).collect(), at: Vec::with_capacity(records.len()) };
        let who = records.iter().zip(hashes).map(|(r, hash)| {
            if &r.record.node_id != node {
                return Who::Nobody;
            }
            let digest: [u8; 16] = mycelium_core::tls::sha256(&[&hash[..], &r.sig].concat())[..16].try_into().expect("16 of 32");
            let had = known.and_then(|k| k.at.binary_search_by_key(&r.record.seq, |e| e.0).ok().map(|i| (k, k.at[i]))).filter(|(_, e)| e.1 == digest);
            let answered = had.and_then(|(k, (_, _, was))| match was {
                NOBODY | UNKNOWN if k.under != under => None,
                NOBODY => Some(Who::Nobody),
                UNKNOWN => Some(Who::Unknown),
                // The key may have gone from the set since, or stand at another place in it.
                i => k.keys.get(i as usize).and_then(|key| self.keys.iter().position(|s| s.key == *key)).map(Who::Key),
            });
            let who = answered.unwrap_or_else(|| {
                #[cfg(test)]
                CHECKED.set(CHECKED.get() + 1);
                match self.of_record(r) {
                    Some(s) => self.keys.iter().position(|k| k.key == s.key).map_or(Who::Nobody, Who::Key),
                    None if self.unknown(r) => Who::Unknown,
                    None => Who::Nobody,
                }
            });
            next.at.push((r.record.seq, digest, match who {
                Who::Key(i) => u16::try_from(i).unwrap_or(NOBODY),
                Who::Unknown => UNKNOWN,
                Who::Nobody => NOBODY,
            }));
            who
        }).collect();
        (who, next)
    }

    /// The keys in these certificate records, which the caller has judged genuine and the node's, with what `ended` says of each: for a
    /// reader with no node. **The newest that has not ended is current**: it is all such a reader can know.
    pub(crate) fn from_records<'a>(
        fleet: mycelium_core::sig::FleetId, records: impl Iterator<Item = &'a [u8]>, unchecked: Vec<PublicKey>, ended: &dyn Fn(&[u8; 32]) -> Option<KeyEnd>,
    ) -> Self {
        let mut found: HashMap<[u8; 32], Signer> = HashMap::new();
        for record in records {
            let Ok(r) = NodeRecord::parse(record) else { continue };
            let key = r.identity.key;
            let (Some(pair), Ok(ed25519)) = (r.pair(), PublicKey::from_bytes(mycelium_core::sig::Suite::Ed25519, &key)) else { continue };
            let ends_ms = mycelium_core::tls::cert_not_after_ms(r.cert).unwrap_or(0);
            Signer::merge(&mut found, Signer::new(key, ed25519, pair, record.into(), r.first_issued_ms, ends_ms, ended(&key)));
        }
        Self { fleet, keys: newest_first(found, |_| true), unchecked, known: None }
    }

    pub(crate) fn certificates(&self) -> impl Iterator<Item = &[u8]> {
        self.keys.iter().map(Signer::certificate)
    }

    pub(crate) fn all(&self) -> &[Signer] {
        &self.keys
    }

    pub(crate) fn is_empty(&self) -> bool {
        self.keys.is_empty()
    }

    pub(crate) fn of_record(&self, r: &SignedAuditRecord) -> Option<&Signer> {
        let keys: Vec<PublicKey> = self.keys.iter().map(|k| k.ed25519.clone()).collect();
        let by = r.signer(self.fleet, &keys)?;
        self.keys.iter().find(|k| k.key == by)
    }

    /// Whether a key signed it whose certificate this node cannot check.
    fn unknown(&self, r: &SignedAuditRecord) -> bool {
        r.signer(self.fleet, &self.unchecked).is_some()
    }

    pub(crate) fn of_checkpoint(&self, c: &SignedAuditCheckpoint) -> Option<&Signer> {
        let keys: Vec<PublicKey> = self.keys.iter().map(|k| k.pair.clone()).collect();
        let by = c.signer(self.fleet, &keys)?;
        self.keys.iter().find(|k| k.pair.id() == by.id())
    }

    /// The keys, for a verification that takes them.
    pub(crate) fn ed25519(&self) -> super::audit::AuditSigners {
        super::audit::AuditSigners::new(self.fleet, self.keys.iter().map(|k| k.ed25519.clone()))
    }
}

/// The keys of `node`, from every certificate of it this node has, each judged as of its own issue.
pub(crate) fn signers(ctx: &TaskCtx, node: &NodeId) -> Signers {
    let Some(tls) = ctx.tls.get() else { return Signers { fleet: no_fleet(), keys: Vec::new(), unchecked: Vec::new(), known: None } };
    let history = &ctx.audit_history;
    let (uri, now) = (mycelium_core::tls::node_uri(node), mycelium_core::sim_seam::wall_now_ms());
    let kept: Vec<Arc<[u8]>> = history.lock().certificates.get(node).into_iter().flatten().map(|(_, r)| Arc::clone(r)).collect();
    let mut offered = super::revocation::certificates_of(ctx, node);
    if node == &ctx.node_id {
        offered.push(tls.node_record().into());
    }
    // The current key: the newest of those this node trusts for the node now.
    let live: HashSet<[u8; 32]> = if node == &ctx.node_id { [tls.verifying_key_bytes()].into() } else { ctx.trusted_keys(node).into_iter().collect() };
    let standing = ctx.key_standing.get(node);
    let (mut found, mut unchecked): (HashMap<[u8; 32], Signer>, Vec<PublicKey>) = Default::default();
    for (record, was_kept) in kept.iter().map(|r| (r, true)).chain(offered.iter().map(|r| (r, false))) {
        let Ok(r) = NodeRecord::parse(record) else { continue };
        let issued = r.identity.issued_ms.unwrap_or(u64::MAX);
        if !r.identity.node_uris.contains(&uri) || issued > now.saturating_add(THEFT_MARGIN_MS) {
            continue;
        }
        if !was_kept && !history.genuine(tls, record, &r) {
            unchecked.extend(PublicKey::from_bytes(mycelium_core::sig::Suite::Ed25519, &r.identity.key));
            continue;
        }
        let key = r.identity.key;
        let (Some(pair), Some(ed25519)) = (r.pair(), ctx.sig_keys.ed25519(&key)) else { continue };
        let ends_ms = mycelium_core::tls::cert_not_after_ms(r.cert).unwrap_or(0);
        let end = standing.as_ref().and_then(|s| s.ended.get(&key)).copied();
        Signer::merge(&mut found, Signer::new(key, ed25519, pair, Arc::clone(record), r.first_issued_ms, ends_ms, end));
    }
    let keys = newest_first(found, |key| live.contains(key));
    let known = history.checked.pin().get(node).cloned();
    Signers { fleet: tls.fleet(), keys, unchecked, known }
}

/// Newest first. Only the newest may be current, and only while it has not ended and `live` says so: one that was replaced anchors nothing, though
/// its certificate has not ended.
fn newest_first(found: HashMap<[u8; 32], Signer>, live: impl Fn(&[u8; 32]) -> bool) -> Vec<Signer> {
    let mut keys: Vec<Signer> = found.into_values().collect();
    keys.sort_by(|a, b| b.first_issued_ms.cmp(&a.first_issued_ms).then(a.key.cmp(&b.key)));
    if let Some(newest) = keys.first_mut()
        && newest.end.is_none()
        && live(&newest.key)
    {
        newest.state = AuditKeyState::Current;
    }
    keys
}

fn no_fleet() -> mycelium_core::sig::FleetId {
    mycelium_core::sig::FleetId::from_bytes([0xff; 32]).expect("not all zeros")
}

// ── The judgment ────────────────────────────────────────────────────────────────────────────

/// A stream as this node judges it.
pub(crate) struct Judged {
    /// Who signed each record: what the next look need not check again.
    checked: Checked,
    pub(crate) records: Vec<JudgedRecord>,
    /// What witnesses say of another record at the seq of one that stands. A note alone makes no conflict: one member could make every stream
    /// one.
    pub(crate) disagreeing: Vec<WitnessNote>,
    /// The lowest seq at which two branches both have support.
    pub(crate) conflict: Option<u64>,
    /// The ends of what stands under the current key now: what this node will remember.
    tips: Vec<Tip>,
    /// The keys that signed a record or a checkpoint held here.
    used: HashSet<[u8; 32]>,
}

impl Judged {
    /// Whether the record at `seq` has this hash, and stands.
    pub(crate) fn has(&self, seq: u64, hash: &[u8; 32]) -> bool {
        let at = self.records.binary_search_by_key(&seq, |r| r.signed.record.seq);
        at.is_ok_and(|i| self.records[i].standing.is_attested() && self.records[i].signed.record.content_hash() == *hash)
    }

    /// The newest record that stands under the node's current key.
    pub(crate) fn newest_under_current(&self) -> Option<(u64, [u8; 32])> {
        self.tips.iter().map(|t| (t.seq, t.hash)).max_by_key(|t| t.0).filter(|(seq, hash)| self.has(*seq, hash))
    }
}

/// The end of a linked run, with the hashes of the run and what it is linked to.
struct Tip {
    seq: u64,
    hash: [u8; 32],
    key: [u8; 32],
    run: HashSet<[u8; 32]>,
}

/// Judge `node`'s stream: `records` in order of seq, `checkpoints` as they are in the store.
pub(crate) fn judge(ctx: &TaskCtx, node: &NodeId, records: Vec<SignedAuditRecord>, checkpoints: &[SignedAuditCheckpoint]) -> Judged {
    let signers = signers(ctx, node);
    let chains = ctx.audit_history.lock().chains.get(node).cloned().unwrap_or_default();
    let notes = ctx.audit_history.notes_on(ctx, node);
    judge_with(node, records, checkpoints, &signers, &chains, &notes)
}

pub(crate) fn judge_with(
    node: &NodeId, records: Vec<SignedAuditRecord>, checkpoints: &[SignedAuditCheckpoint], signers: &Signers, chains: &[Chain], notes: &[WitnessNote],
) -> Judged {
    let mut used = HashSet::new();
    let hashes: Vec<[u8; 32]> = records.iter().map(|r| r.record.content_hash()).collect();
    let (who, checked) = signers.who_signed(node, &records, &hashes);
    let by: Vec<Option<&Signer>> = who.iter().map(|w| if let Who::Key(i) = w { signers.keys.get(*i) } else { None }).inspect(|s| used.extend(s.map(|s| s.key))).collect();
    // What the node's current key says the chain was: the hash of the record below each checkpoint.
    let mut vouched: HashMap<[u8; 32], [u8; 32]> = HashMap::new();
    for c in checkpoints.iter().filter(|c| &c.checkpoint.node_id == node) {
        if let Some(s) = signers.of_checkpoint(c) {
            used.insert(s.key);
            if s.state == AuditKeyState::Current {
                vouched.insert(c.checkpoint.prev_hash, s.key);
            }
        }
    }
    // A point counts unless its key was stolen and it was seen later than shortly before that.
    let seen: HashMap<[u8; 32], u64> = chains
        .iter()
        .flat_map(|c| &c.points)
        .filter(|p| signers.keys.iter().find(|s| s.key == p.key).and_then(|s| s.end).and_then(|e| e.stolen).is_none_or(|since| {
            before_theft(p.at_ms, since)
        }))
        .map(|p| (p.hash, p.at_ms))
        .collect();
    // What each witness says it saw, by the record. A node is no witness of itself.
    let mut noted: HashMap<(u64, [u8; 32]), Vec<&WitnessNote>> = HashMap::new();
    // Nor did anybody see a record well before its own date.
    let dated: HashMap<u64, u64> = records.iter().map(|r| (r.record.seq, mycelium_core::hlc::physical_ms(r.record.hlc))).collect();
    for n in notes.iter().filter(|n| &n.witness != node && dated.get(&n.seq).is_some_and(|ms| *ms <= n.at_ms.saturating_add(THEFT_MARGIN_MS))) {
        noted.entry((n.seq, n.content_hash)).or_default().push(n);
    }
    // The witnesses of this record or of one above it, each with the earliest time it gave.
    let mut witnesses: HashMap<&NodeId, u64> = HashMap::new();
    // From the newest record down: what stands above a record, through the links.
    #[derive(Clone, Copy, Default)]
    struct Support {
        /// The current key signed something above it, or it.
        current: bool,
        /// The earliest time a point at or above it was seen.
        seen: Option<u64>,
    }
    let mut standing = vec![AuditStanding::Unattested(AuditDoubt::NotSigned); records.len()];
    let mut tips: Vec<Tip> = Vec::new();
    let mut above: Option<([u8; 32], Support)> = None;
    for i in (0..records.len()).rev() {
        let r = &records[i].record;
        let Some(signer) = by[i] else {
            if who[i] == Who::Unknown {
                standing[i] = AuditStanding::Unattested(AuditDoubt::SignerUnknown);
            }
            continue;
        };
        let linked = above.filter(|(prev, _)| *prev == hashes[i]).map(|(_, s)| s);
        let mut has = linked.unwrap_or_default();
        if linked.is_none() {
            witnesses.clear();
        }
        for n in noted.get(&(r.seq, hashes[i])).into_iter().flatten() {
            witnesses.entry(&n.witness).and_modify(|at| *at = (*at).min(n.at_ms)).or_insert(n.at_ms);
        }
        let own = signer.state == AuditKeyState::Current;
        has.current |= own || vouched.contains_key(&hashes[i]);
        has.seen = [has.seen, seen.get(&hashes[i]).copied()].into_iter().flatten().min();
        standing[i] = stands(r, signer, has.current, has.seen, &witnesses);
        if has.current {
            if linked.is_none_or(|l| !l.current) {
                tips.push(Tip { seq: r.seq, hash: hashes[i], key: vouched.get(&hashes[i]).copied().unwrap_or(signer.key), run: HashSet::new() });
            }
            let run = &mut tips.last_mut().expect("pushed above").run;
            run.extend([hashes[i], r.prev_hash]);
        }
        above = Some((r.prev_hash, has));
    }
    // A point says another record was at the seq of one that stands: two branches.
    let points: HashMap<u64, HashSet<[u8; 32]>> = chains.iter().flat_map(|c| &c.points).filter(|p| seen.contains_key(&p.hash)).fold(HashMap::new(), |mut m, p| {
        m.entry(p.seq).or_insert_with(HashSet::new).insert(p.hash);
        m
    });
    let conflict = (0..records.len())
        .filter(|&i| standing[i].is_attested() && points.get(&records[i].record.seq).is_some_and(|at| at.iter().any(|h| *h != hashes[i])))
        .map(|i| records[i].record.seq)
        .min()
        .into_iter()
        .chain(points.iter().filter(|(_, at)| at.len() > 1).map(|(seq, _)| *seq))
        .min();
    if let Some(from) = conflict {
        for (s, r) in standing.iter_mut().zip(&records) {
            if r.record.seq >= from && s.is_attested() {
                *s = AuditStanding::Conflict;
            }
        }
    }
    let mut disagreeing: Vec<WitnessNote> = notes.iter().filter(|n| &n.witness != node).filter(|n| {
        records.binary_search_by_key(&n.seq, |r| r.record.seq).is_ok_and(|i| standing[i].is_attested() && hashes[i] != n.content_hash)
    }).cloned().collect();
    disagreeing.sort_by_key(|n| (n.seq, n.at_ms));
    Judged { checked, disagreeing, records: records.into_iter().zip(standing).map(|(signed, standing)| JudgedRecord { signed, standing }).collect(), conflict, tips, used }
}

/// Whether what was seen at `at_ms` was there before a theft at `since` (HLC), with room for clocks that differ.
fn before_theft(at_ms: u64, since: u64) -> bool {
    at_ms.saturating_add(THEFT_MARGIN_MS) <= mycelium_core::hlc::physical_ms(since)
}

fn stands(r: &AuditRecord, signer: &Signer, current: bool, seen: Option<u64>, witnesses: &HashMap<&NodeId, u64>) -> AuditStanding {
    if signer.state == AuditKeyState::Current {
        return AuditStanding::Attested { basis: AuditBasis::CurrentKey, key: AuditKeyState::Current };
    }
    if signer.end.is_some_and(|e| r.hlc > e.cut_off) {
        return AuditStanding::Unattested(AuditDoubt::AfterKeyEnded);
    }
    let key = signer.state;
    let stolen = key == AuditKeyState::Stolen;
    // The point may be of a newer key on top, seen after the theft: then it shows nothing of what a stolen key signed.
    let in_time = |at: &u64| signer.end.and_then(|e| e.stolen).is_none_or(|since| before_theft(*at, since));
    let seen = seen.filter(in_time);
    let witnessed = || {
        let at: Vec<u64> = witnesses.values().copied().filter(in_time).collect();
        at.iter().min().map(|at_ms| AuditBasis::Witnessed { witnesses: at.len() as u32, at_ms: *at_ms })
    };
    // Under a good key the node's own link is enough. After a theft it is the least: what was seen before is more, by this node or by others.
    let basis = match (stolen, current, seen) {
        (false, true, _) => Some(AuditBasis::LinkedByCurrentKey),
        (_, _, Some(at_ms)) => Some(AuditBasis::SeenHere { at_ms }),
        (true, true, None) => witnessed().or(Some(AuditBasis::OwnWord)),
        (_, false, None) => witnessed(),
    };
    match basis {
        Some(basis) => AuditStanding::Attested { basis, key },
        None if stolen => AuditStanding::Unattested(AuditDoubt::KeyStolen),
        None => AuditStanding::Unattested(AuditDoubt::NotLinked),
    }
}

// ── What is remembered ──────────────────────────────────────────────────────────────────────

/// A place in a stream this node saw standing.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub(crate) struct Point {
    pub(crate) seq: u64,
    pub(crate) hash: [u8; 32],
    /// The key under which it stood.
    key: [u8; 32],
    /// When this node saw it, Unix ms.
    pub(crate) at_ms: u64,
}

/// Points of one linked run of a stream, oldest first.
#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
pub(crate) struct Chain {
    pub(crate) points: Vec<Point>,
}

impl Point {
    pub(crate) fn new(seq: u64, hash: [u8; 32], key: [u8; 32], at_ms: u64) -> Self {
        Self { seq, hash, key, at_ms }
    }
}

impl Chain {
    /// Remember `p`, and let go of the point whose loss leaves the smallest gap for its age. The first and the last stay.
    pub(crate) fn push(&mut self, p: Point) {
        self.points.push(p);
        if self.points.len() > MAX_POINTS {
            let gap = |i: usize| {
                let (before, here, after) = (self.points[i - 1].at_ms, self.points[i].at_ms, self.points[i + 1].at_ms);
                (after.saturating_sub(before)) as f64 / (p.at_ms.saturating_sub(here) as f64 + 1.0)
            };
            let least = (1..self.points.len() - 1).min_by(|a, b| gap(*a).total_cmp(&gap(*b)));
            least.map(|i| self.points.remove(i));
        }
    }
}

/// A checkpoint this node made.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub(crate) struct OwnCheckpoint {
    pub(crate) seq: u64,
    pub(crate) prev_hash: [u8; 32],
    pub(crate) key: [u8; 32],
}

/// One entry of the journal. The newest `Points` of a stream replaces the ones before it.
#[derive(Clone, Debug, Serialize, Deserialize)]
enum Entry {
    Certificate { node: NodeId, record: Vec<u8> },
    Points { node: NodeId, version: u64, chains: Vec<Chain> },
    OwnCheckpoint(OwnCheckpoint),
}

#[derive(Default)]
pub(crate) struct Remembered {
    /// The certificate record of each key that signed a record held here, by node and key.
    certificates: HashMap<NodeId, HashMap<[u8; 32], Arc<[u8]>>>,
    chains: HashMap<NodeId, Vec<Chain>>,
    own_checkpoints: Vec<OwnCheckpoint>,
    /// The journal, from the start to the last look of a shutdown.
    journal: Option<Arc<super::journal::Journal>>,
    /// What the journal has not been given.
    unwritten: Vec<Entry>,
    version: u64,
    /// The streams with a conflict, or whose chains found no place, as last looked at: each is said once.
    conflicts: HashMap<NodeId, u64>,
    full: HashSet<NodeId>,
    /// The notes this node wrote on request, by stream: up to which seq, and when.
    on_request: HashMap<NodeId, (u64, u64)>,
}

/// See the module.
#[derive(Default)]
pub(crate) struct AuditHistory {
    inner: Mutex<Remembered>,
    /// Whether a certificate is genuine as of its issue, by digest, with the roots generation it was judged under.
    verdicts: papaya::HashMap<[u8; 32], (u64, bool)>,
    pub(crate) wake: tokio::sync::Notify,
    /// Who signed the records of each stream, as the last look found it.
    checked: papaya::HashMap<NodeId, Arc<Checked>>,
    /// What witnesses said of every stream, as the last look found it. `None` before the first.
    notes: arc_swap::ArcSwapOption<Notes>,
}

/// A history journal opened and read ([`AuditHistory::open`]).
pub(crate) struct Opened {
    journal: Arc<super::journal::Journal>,
    read: Remembered,
}

impl AuditHistory {
    fn lock(&self) -> std::sync::MutexGuard<'_, Remembered> {
        self.inner.lock().unwrap_or_else(|e| e.into_inner())
    }

    fn genuine(&self, tls: &mycelium_core::tls::NodeTls, record: &[u8], parsed: &NodeRecord<'_>) -> bool {
        let digest = mycelium_core::tls::sha256(record);
        let verdicts = self.verdicts.pin();
        if let Some((_, good)) = verdicts.get(&digest).filter(|(generation, _)| *generation == tls.roots_generation()) {
            return *good;
        }
        let (generation, verdict) = tls.verify_node_record_as_issued(parsed);
        if verdicts.len() >= VERDICTS_MAX {
            verdicts.clear();
        }
        verdicts.insert(digest, (generation, verdict.is_ok()));
        verdict.is_ok()
    }

    /// Where the journal lies under `[persistence]`.
    pub(crate) fn path(p: &crate::config::PersistenceConfig, node: &NodeId) -> std::path::PathBuf {
        p.base_path.join(node.to_string()).join("audit").join("history.journal")
    }

    /// Open the journal and read it back, for a start that may yet be refused: [`install`](Self::install) takes it up. Refused where an
    /// entry does not read: a node does not guess at what it saw.
    pub(crate) fn open(path: &std::path::Path) -> Result<Opened, String> {
        let journal = super::journal::Journal::open(path, STREAM).map_err(|e| format!("{}: {e}", path.display()))?;
        let entries = super::journal::read_journal(path).map_err(|e| format!("{}: {e}", path.display()))?;
        let mut read = Remembered::default();
        for (i, bytes) in entries.iter().enumerate() {
            match mycelium_core::serde_fixint::from_slice(bytes).map_err(|e| format!("{}: entry {i}: {e}", path.display()))? {
                Entry::Certificate { node, record } => {
                    let key = NodeRecord::parse(&record).map_err(|e| format!("{}: entry {i}: {e}", path.display()))?.identity.key;
                    read.certificates.entry(node).or_default().insert(key, record.into());
                }
                Entry::Points { node, version, chains } => {
                    read.version = read.version.max(version);
                    read.chains.insert(node, chains);
                }
                Entry::OwnCheckpoint(c) => read.own_checkpoints.push(c),
            }
        }
        Ok(Opened { journal, read })
    }

    pub(crate) fn install(&self, opened: Opened) {
        *self.lock() = Remembered { journal: Some(opened.journal), ..opened.read };
    }

    pub(crate) fn made_checkpoint(&self, c: OwnCheckpoint) {
        let mut inner = self.lock();
        inner.own_checkpoints.push(c);
        // The newest are the ones pruned to.
        let extra = inner.own_checkpoints.len().saturating_sub(MAX_POINTS);
        inner.own_checkpoints.drain(..extra);
        inner.unwritten.push(Entry::OwnCheckpoint(c));
        drop(inner);
        self.wake.notify_one();
    }

    /// The checkpoints this node made under `key`, newest last.
    pub(crate) fn own_checkpoints(&self, key: &[u8; 32]) -> Vec<OwnCheckpoint> {
        self.lock().own_checkpoints.iter().filter(|c| c.key == *key).copied().collect()
    }

    /// The last point of its own stream this node remembers having seen.
    pub(crate) fn last_seen(&self, node: &NodeId) -> Option<Point> {
        self.lock().chains.get(node)?.iter().filter_map(|c| c.points.last()).max_by_key(|p| p.at_ms).copied()
    }

    /// The notes on `node`'s stream that count here: not one under a key called stolen since.
    pub(crate) fn notes_on(&self, ctx: &TaskCtx, node: &NodeId) -> Vec<WitnessNote> {
        let notes = self.notes.load();
        let on = notes.as_ref().and_then(|n| n.get(node)).cloned().unwrap_or_default();
        on.into_iter().filter(|n| ctx.key_standing.end_of(&n.witness, &n.key).is_none_or(|e| e.stolen.is_none())).collect()
    }

    /// A note this node has just written, before it reads it back.
    pub(crate) fn take_in(&self, stream: NodeId, note: WitnessNote) {
        self.notes.rcu(|had| {
            let mut notes = had.as_deref().cloned().unwrap_or_default();
            notes.entry(stream.clone()).or_default().push(note.clone());
            Some(Arc::new(notes))
        });
    }

    /// Whether this node has looked at all.
    #[cfg(test)]
    pub(crate) fn has_looked(&self) -> bool {
        self.notes.load().is_some()
    }

    /// Look again without waiting for the next turn.
    pub(crate) fn look_again_soon(&self) {
        self.wake.notify_one();
    }

    pub(crate) fn noted_lately(&self, node: &NodeId, now: u64, within_ms: u64) -> Option<(u64, u64)> {
        self.lock().on_request.get(node).copied().filter(|(_, at)| now.saturating_sub(*at) < within_ms)
    }

    pub(crate) fn noted_on_request(&self, node: NodeId, seq: u64, now: u64) {
        let mut inner = self.lock();
        inner.on_request.retain(|_, (_, at)| now.saturating_sub(*at) < LOOK_EVERY.as_millis() as u64);
        inner.on_request.insert(node, (seq, now));
    }

    /// The streams in which two branches have support, and those with a chain that found no place.
    pub(crate) fn troubles(&self) -> (usize, usize) {
        let inner = self.lock();
        (inner.conflicts.len(), inner.full.len())
    }

    /// Take in what a look at `node`'s stream showed.
    fn remember(&self, node: &NodeId, judged: &Judged, signers: &Signers, held: &HashSet<[u8; 32]>, now: u64) {
        let mut inner = self.lock();
        let Remembered { certificates, chains, unwritten, version, conflicts, full, .. } = &mut *inner;
        // A certificate is kept while a record or a checkpoint its key signed is held. Only a CA this node trusts, or trusted when
        // it kept it, makes one that is; so what a member can add is bounded by the keys the CA certified for it.
        let kept = certificates.entry(node.clone()).or_default();
        kept.retain(|key, _| judged.used.contains(key));
        for s in signers.keys.iter().filter(|s| judged.used.contains(&s.key)) {
            if kept.get(&s.key).is_none_or(|had| **had != *s.record) {
                kept.insert(s.key, Arc::clone(&s.record));
                unwritten.push(Entry::Certificate { node: node.clone(), record: s.record.to_vec() });
            }
        }
        let known = chains.entry(node.clone()).or_default();
        let before = known.clone();
        // A stolen key's points from after the theft are nobody's evidence, and give up their place.
        for c in known.iter_mut() {
            c.points.retain(|p| signers.keys.iter().find(|s| s.key == p.key).and_then(|s| s.end).and_then(|e| e.stolen).is_none_or(|since| {
                before_theft(p.at_ms, since)
            }));
        }
        known.retain(|c| !c.points.is_empty());
        let mut no_place = false;
        for tip in &judged.tips {
            let p = Point { seq: tip.seq, hash: tip.hash, key: tip.key, at_ms: now };
            match known.iter_mut().find(|c| c.points.iter().any(|q| tip.run.contains(&q.hash))) {
                Some(c) if c.points.last().is_some_and(|q| q.hash == p.hash) => {}
                Some(c) => c.push(p),
                None => {
                    // A chain none of whose records is here any more is past: it is kept, and gives way to newer past ones only.
                    let past = |c: &Chain| !c.points.iter().any(|q| held.contains(&q.hash));
                    if known.iter().filter(|c| !past(c)).count() < MAX_CHAINS {
                        known.push(Chain { points: vec![p] });
                        if known.iter().filter(|c| past(c)).count() > MAX_CHAINS
                            && let Some(oldest) = (0..known.len()).filter(|&i| past(&known[i])).min_by_key(|&i| known[i].points.last().map(|q| q.at_ms))
                        {
                            known.remove(oldest);
                        }
                    } else {
                        no_place = true;
                    }
                }
            }
        }
        if *known != before {
            *version += 1;
            unwritten.push(Entry::Points { node: node.clone(), version: *version, chains: known.clone() });
        }
        let new_conflict = match judged.conflict {
            Some(seq) => conflicts.insert(node.clone(), seq) != Some(seq),
            None => {
                conflicts.remove(node);
                false
            }
        };
        let new_full = if no_place { full.insert(node.clone()) } else { full.remove(node) && false };
        drop(inner);
        if new_conflict {
            tracing::error!(%node, seq = judged.conflict, "audit: two branches of this node's audit stream both have support from this seq on: the node signed two \
                histories, or somebody with its key did. Neither is chosen (docs/operations/audit.md §3)");
        }
        if new_full {
            tracing::warn!(%node, "audit: this node remembers points of {MAX_CHAINS} separate chains of this node's audit stream and takes no more: \
                look at the stream (docs/operations/audit.md §3)");
        }
    }

    /// Hand what is unwritten to the journal; what it does not take is kept for the next time.
    async fn write(&self) {
        let todo = std::mem::take(&mut self.lock().unwritten);
        let Some(journal) = self.lock().journal.clone() else { return };
        let mut left = todo.into_iter();
        while let Some(entry) = left.next() {
            let bytes = match mycelium_core::serde_fixint::to_vec(&entry) {
                Ok(b) => b,
                Err(e) => {
                    tracing::error!(error = %e, "audit: an entry of the history journal does not serialise");
                    continue;
                }
            };
            if let Err(e) = journal.append(bytes).await {
                tracing::warn!(error = %e, "audit: the history journal did not take an entry; it is tried again at the next look");
                let mut inner = self.lock();
                let newer = std::mem::take(&mut inner.unwritten);
                inner.unwritten = std::iter::once(entry).chain(left).chain(newer).collect();
                return;
            }
        }
    }

    /// Leave one entry a stream, a certificate and a checkpoint in the journal.
    async fn compact(&self) {
        let Some(journal) = self.lock().journal.clone() else { return };
        let (mut versions, mut certificates, mut checkpoints) = (HashMap::new(), HashSet::new(), HashSet::new());
        {
            let inner = self.lock();
            certificates.extend(inner.certificates.values().flat_map(HashMap::values).map(|r| mycelium_core::tls::sha256(r)));
            checkpoints.extend(inner.own_checkpoints.iter().map(|c| (c.seq, c.prev_hash)));
        }
        let entries = match super::journal::read_journal(journal.path()) {
            Ok(e) => e,
            Err(e) => return tracing::warn!(error = %e, "audit: the history journal was not compacted"),
        };
        for bytes in &entries {
            if let Ok(Entry::Points { node, version, .. }) = mycelium_core::serde_fixint::from_slice(bytes) {
                versions.entry(node).and_modify(|v: &mut u64| *v = (*v).max(version)).or_insert(version);
            }
        }
        let keep: super::journal::KeepRecord = Box::new(move |b: &[u8]| match mycelium_core::serde_fixint::from_slice(b) {
            Ok(Entry::Points { node, version, .. }) => versions.get(&node).is_none_or(|v| version >= *v),
            Ok(Entry::Certificate { record, .. }) => certificates.contains(&mycelium_core::tls::sha256(&record)),
            Ok(Entry::OwnCheckpoint(c)) => checkpoints.contains(&(c.seq, c.prev_hash)),
            Err(_) => true,
        });
        if let Err(e) = journal.rewrite(keep).await {
            tracing::warn!(error = %e, "audit: the history journal was not compacted");
        }
    }
}

/// Look at every stream held here, remember what stands, take in what witnesses say, and note what is due.
pub(crate) fn look(ctx: &TaskCtx) {
    let now = super::audit_witness::fleet_now(ctx);
    let before = ctx.audit_history.notes.load_full();
    let (mut notes, mut owed, mut lowest): (Notes, Vec<_>, HashMap<NodeId, u64>) = Default::default();
    for node in super::audit::stream_nodes(ctx) {
        let (judged, said) = look_at(ctx, &node);
        lowest.extend(judged.records.first().map(|r| (node.clone(), r.signed.record.seq)));
        for (stream, note) in said {
            notes.entry(stream).or_default().push(note);
        }
        // By the notes of the look before this one. At the first look there is none, so nothing is owed yet.
        if before.is_some() {
            owed.extend(super::audit_witness::owed(ctx, &node, &judged, &ctx.audit_history.notes_on(ctx, &node), now));
        }
    }
    ctx.audit_history.checked.pin().retain(|node, _| lowest.contains_key(node));
    let wrote = super::audit_witness::round(ctx, owed, before.as_deref().unwrap_or(&Notes::new()), &mut notes, &lowest, now);
    ctx.audit_history.notes.store(Some(Arc::new(notes)));
    if wrote {
        ctx.audit_history.look_again_soon();
    }
}

/// The notes on `node`'s stream as they are in the store now, not as the last look found them: for a file that is made just after a note was asked
/// for. Only the streams that speak of it are judged.
pub(crate) fn notes_now(ctx: &TaskCtx, node: &NodeId) -> Vec<WitnessNote> {
    let speaks = |w: &NodeId| super::audit::read_stream(ctx, w).iter().any(|r| super::audit_witness::read(&r.record, [0; 32]).iter().any(|(stream, _)| stream == node));
    super::audit::stream_nodes(ctx)
        .iter()
        .filter(|w| *w != node && speaks(w))
        .flat_map(|w| look_at(ctx, w).1)
        .filter(|(stream, n)| stream == node && ctx.key_standing.end_of(&n.witness, &n.key).is_none_or(|e| e.stolen.is_none()))
        .map(|(_, n)| n)
        .collect()
}

/// Look at one stream: what is judged of it, and what its owner says there of others' streams. A note counts where it stands without the
/// help of other notes, and not on its owner's word after a theft.
pub(crate) fn look_at(ctx: &TaskCtx, node: &NodeId) -> (Judged, Vec<(NodeId, WitnessNote)>) {
    let (records, _) = super::audit::read_stream_checked(ctx, node);
    let held: HashSet<[u8; 32]> = records.iter().flat_map(|r| [r.record.content_hash(), r.record.prev_hash]).collect();
    let signers = signers(ctx, node);
    let chains = ctx.audit_history.lock().chains.get(node).cloned().unwrap_or_default();
    let mut judged = judge_with(node, records, &super::audit::stored_checkpoints(ctx, node), &signers, &chains, &[]);
    ctx.audit_history.checked.pin().insert(node.clone(), Arc::new(std::mem::take(&mut judged.checked)));
    ctx.audit_history.remember(node, &judged, &signers, &held, mycelium_core::sim_seam::wall_now_ms());
    let said = judged
        .records
        .iter()
        .filter(|r| super::audit_witness::is_note(&r.signed.record))
        .filter(|r| matches!(r.standing, AuditStanding::Attested { basis, .. } if basis != AuditBasis::OwnWord))
        .filter_map(|r| Some(super::audit_witness::read(&r.signed.record, signers.of_record(&r.signed)?.key)))
        .flatten()
        // A note dated ahead of this node's clock counts when its time has come.
        .filter(|(_, n)| n.at_ms <= mycelium_core::sim_seam::wall_now_ms().saturating_add(THEFT_MARGIN_MS))
        .collect();
    (judged, said)
}

/// The node's look at the streams: shortly after its start, every [`LOOK_EVERY`], when a checkpoint was made or a note, and once at the end.
pub(crate) async fn run(ctx: Arc<TaskCtx>, mut stop: tokio::sync::watch::Receiver<bool>) {
    // Whoever starts this node again in this process opens the journal anew, whatever still holds the context.
    struct Closes(Arc<TaskCtx>);
    impl Drop for Closes {
        fn drop(&mut self) {
            self.0.audit_history.lock().journal = None;
        }
    }
    let _closes = Closes(Arc::clone(&ctx));
    let mut looks = 0u32;
    loop {
        let wait = if looks == 0 { FIRST_LOOK } else { LOOK_EVERY };
        let last = tokio::select! {
            _ = stop.wait_for(|v| *v) => true,
            () = ctx.audit_history.wake.notified() => false,
            () = mycelium_core::sim_seam::sleep_ms("audit.look", wait.as_millis() as u64) => false,
        };
        let at = Arc::clone(&ctx);
        if tokio::task::spawn_blocking(move || look(&at)).await.is_err() {
            return;
        }
        ctx.audit_history.write().await;
        looks += 1;
        if !last && looks.is_multiple_of(144) {
            ctx.audit_history.compact().await;
        }
        if last {
            return;
        }
    }
}

#[cfg(test)]
thread_local! {
    /// How many records this thread has checked the signature of, in a judgment.
    pub(crate) static CHECKED: std::cell::Cell<u64> = const { std::cell::Cell::new(0) };
}

#[cfg(test)]
#[path = "audit_history_tests.rs"]
pub(crate) mod tests;
