//! Key revocation and key standing (WS-D / D1; post-360 plan row Q) — who may revoke a node's key,
//! and which of its keys verify. The decision record is `docs/design/revocation-authority.md` (rev 3);
//! this module is its fold.
//!
//! ## Standing
//!
//! A key has **standing** for node N only through a **certificate record**:
//! `sys/identity-cert/{N}/{key-hex}` = a certificate the fleet CA issued for that key, naming N by a
//! `mycelium://{N}` URI, **with the CA's endorsement of N's key pair** (`mycelium_core::tls::NodeRecord`, judged by
//! `NodeTls::verify_node_record`; without the endorsement it counts for nothing, `identity_cert_refused`), with an issuance time (its serial, in ms) no later than
//! `wall_now_ms` plus the skew bound — a later one is counted (`identity_cert_future`) and ignored.
//! A node with such a record is **anchored**, and its trusted keys are **exactly its anchored keys
//! it has not revoked**: a bare or first-sighted identity key, a legacy IP-only handshake anchor, a
//! key from a v1 sealed record alone — none verifies as an anchored node. A node without one is a
//! **legacy** node, judged from `peer_keys` as before row Q, and **no revocation of its keys counts**
//! until it is re-anchored (the window `deprecations.md` §39 states).
//!
//! ## Who may revoke whom
//!
//! A revocation of key P for node N, signed by S, counts iff S is an anchored key of N and either P
//! is not anchored, or S was **first** certified strictly after P was (each certificate says when its key
//! first was, so one made again for an old key never raises its rank). A revocation this node has counted stays counted; a node whose own
//! records show its key revoked refuses to start. History (the audit chain) verifies under a separate,
//! verify-only set: every key held for a node minus the keys it revoked (`CoreCtx::history_keys`). Authority flows only to the
//! past: a thief holding an old key cannot revoke a newer one, whatever else it holds, and a node that
//! rotates (`rotate_identity_on_compromise` mints the new key's certificate) or is re-issued a
//! certificate by the operator outranks every older key. Two keys issued in the same millisecond are
//! siblings: neither revokes the other. There are no succession links and no voting among
//! successors — every successor is a certificate, so nothing needs designating.
//!
//! ## Records
//!
//! A revocation lives at `sys/revocation/{N}/{P-hex}/{S-hex}` — keyed `(P, S)`, so a thief's later
//! write or a tombstone never replaces the owner's — as the **v1 bytes unchanged**
//! ([`SignedRevocation`], signed by S) followed by a trailer ([`RevocationTrailer`]: the revoker, the
//! certificates of S and P, a signature by S over both). A 2.32 node decodes the prefix
//! (`serde_fixint::from_slice` ignores trailing bytes) and judges it by its old rule; this node judges
//! it from its own contents, so hiding N's certificate records cannot stop it. A v1 record at the old
//! path `sys/revocation/{N}/{P-hex}` is judged by the same rule, its signer being whichever of N's
//! anchored keys its signature verifies under.
//!
//! ## Order, restart, hiding
//!
//! A revocation seen after a write was verified does not un-apply it (detection, not prevention);
//! every verification after it refuses. The fold recomputes a node's standing as a whole from the
//! store, the certificates carried in revocations and the **journal**: every revocation this node
//! counts is appended to a node-local journal (`src/agent/journal.rs`, when persistence is
//! configured), so a revocation hidden while the node was down still counts after its restart. The
//! journal is bounded (64 per node, 65 536 in all); a node whose budget is full is **saturated** and
//! trusts only its newest anchored key — failing closed, never open. **Kept anchors** (identity-and-lifecycle
//! I2, R4): an anchored key keeps its certificates (at most two, one per issuer), journaled under
//! `[persistence]`, so hiding a certificate record does not demote a node, in-process or across a restart. A
//! kept certificate is removed only when it fails the roots this node trusts now — re-judged at every change of
//! roots and at start — and a node left with none trusts nothing, never reverting to legacy.
//! **The journal of kept anchors is compacted** when its budget is met: a record leaves when its certificate is no
//! longer kept, except the last record of a peer with nothing kept, which is the memory that keeps such a peer from
//! reading as legacy after a restart. Throughout, the journaled set never names a certificate the file does not
//! hold — `anchors_durable_for` rests on it — and [`compact`] argues that against every interleaving of an append,
//! its settle, a rewrite and a change of what is kept.
//! The owner republishes its certificate and its revocations at start, periodically, and whenever its
//! records under these prefixes change (the `sys/` tripwire counts the foreign write).

use serde::{Deserialize, Serialize};
use std::collections::{HashMap, HashSet};
use std::sync::atomic::{AtomicBool, AtomicU64, AtomicUsize, Ordering};
use std::sync::Arc;

use crate::node_id::NodeId;
use mycelium_core::tls::ca_revocation::CA_REVOCATION_PREFIX;
use mycelium_core::removal::{KeyEnd, NodeStanding};
use mycelium_core::tls::{sha256, CertSpan, EndorsementVerdict, NodeRecord};
use mycelium_core::CoreCtx;
use super::record_memory::{turns, Pass, RecordMemory};
use super::revocation_record::{Ending, RevocationKind, SignedRevocation, MAX_REVOCATION};
use super::TaskCtx;

/// KV namespace owned by the revocation log: `sys/revocation/{node}/{revoked-key-hex}[/{revoker-hex}]`.
pub const REVOCATION_PREFIX: &str = mycelium_core::signal::kv_ns::REVOCATION;
/// KV namespace of certificate records: `sys/identity-cert/{node}/{key-hex}`.
pub const CERT_PREFIX: &str = mycelium_core::signal::kv_ns::IDENTITY_CERT;

/// At most this many anchored keys per node are considered, newest first.
pub(crate) const MAX_CERTS_PER_NODE: usize = 16;
/// The most keys of one node this node remembers as ended. Past it the oldest **retired** key leaves, which 64 newer keys keep
/// out of the 16 it trusts; a node with 64 stolen keys is saturated.
pub(crate) const JOURNAL_PER_NODE: usize = 64;
/// What the counted revocations, and what the kept certificates, may each take of the journal.
const JOURNAL_BYTES: usize = 256 << 20;
/// Counted revocations journaled in all: as many as fit [`JOURNAL_BYTES`] at their longest.
pub(crate) const JOURNAL_TOTAL: usize = JOURNAL_BYTES / MAX_REVOCATION;
/// Revocation records of one node whose signatures and certificates one fold checks for the first time. One already checked
/// costs a hash for as long as it is in the store ([`RecordMemory`]), and where more wait another fold follows by
/// itself (`IdentityLedger::more`): junk delays a genuine record that arrives by twice the time its checking takes, since the
/// watcher rests as long as it works. What this node writes or is given to carry does not wait for a fold.
pub(crate) const FRESH_PER_FOLD: usize = 64;
/// For one ended key, the records of how many of the keys that ended it are remembered.
const REVOKERS_KEPT: usize = 4;
/// Superseded records in the journal before it is rewritten without them.
const COMPACT_AFTER: usize = 64;
/// Distinct certificates whose CA check is cached before the cache is cleared.
const CERT_CACHE_MAX: usize = 4_096;
/// The skew a certificate's issuance may run ahead of this node's wall clock when
/// `max_clock_drift_ms` is 0 (no drift bound).
const DEFAULT_SKEW_MS: u64 = 300_000;

pub(super) fn hex32(k: &[u8; 32]) -> String {
    let mut s = String::with_capacity(64);
    for b in k {
        s.push_str(&format!("{b:02x}"));
    }
    s
}

fn parse_hex32(s: &str) -> Option<[u8; 32]> {
    if s.len() != 64 || !s.bytes().all(|b| b.is_ascii_hexdigit() && !b.is_ascii_uppercase()) {
        return None;
    }
    let mut out = [0u8; 32];
    for (i, o) in out.iter_mut().enumerate() {
        *o = u8::from_str_radix(&s[2 * i..2 * i + 2], 16).ok()?;
    }
    Some(out)
}

/// The path of `node`'s certificate record for `key`.
pub fn cert_record_key(node: &NodeId, key: &[u8; 32]) -> String {
    format!("{CERT_PREFIX}{node}/{}", hex32(key))
}

// ── The ledger: this node's memory of standing across a fold ───────────────────────────────────

#[derive(Serialize, Deserialize)]
enum JournalEntry {
    Counted { node: String, path: String, bytes: Vec<u8> },
    Saturated { node: String },
    /// A certificate this node keeps as one of `node`'s anchors (identity-and-lifecycle I2, R4): appended after it is
    /// held in memory (store, then WAL), on its own budget line. Last, so the variants before it keep their encoding;
    /// an older binary skips it with its "did not decode" warning.
    Anchor { node: String, der: Vec<u8> },
    /// A revocation by the fleet's CA ([`ca_ended`](super::ca_ended)). Never compacted away: only the CA can make one.
    EndedByCa { bytes: Vec<u8> },
    /// A record of an authority ([`standing`](super::standing)). Never compacted away: only a key on this node's list makes one.
    Standing { bytes: Vec<u8> },
}

/// Kept anchor certificates journaled per node before further ones live in memory only.
pub(crate) const ANCHOR_JOURNAL_PER_NODE: usize = 2 * MAX_CERTS_PER_NODE;
/// Kept anchor certificates journaled in all.
pub(crate) const ANCHOR_JOURNAL_TOTAL: usize = JOURNAL_BYTES / mycelium_core::tls::node_record::MAX_NODE_RECORD;
/// Certificates an anchor keeps: one per issuer, and two issuers at once is a succession's widened phase.
pub(crate) const KEPT_CERTS_PER_ANCHOR: usize = 2;
/// The roots generation a kept certificate restored from the journal carries: no generation's, so the first fold
/// re-judges it against the roots this process has.
const UNJUDGED: u64 = u64::MAX;

/// One certificate record an anchor keeps (identity-and-lifecycle I2, R4): the record itself, never its digest, so it
/// can be re-judged against new roots after its record has left the store.
#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) struct KeptCert {
    der: Arc<[u8]>,
    /// Its SHA-256, kept with it: every fold asks for it several times for each certificate, and a record is 5.7 KB.
    digest: [u8; 32],
    /// The certificate's issuer name (DER) — one kept certificate per issuer.
    issuer: Vec<u8>,
    /// When its key was first certified for the node, ms, then its own issue: the anchor's rank is the lowest first among
    /// its kept certificates.
    issued: (u64, u64),
    /// The roots generation it was last judged under ([`UNJUDGED`] when restored from the journal).
    judged: u64,
    /// Its `notAfter` (ms): once the wall clock reaches it the certificate is judged again, in-process as at a restart
    /// (#805's review F3), and an expired one is dropped.
    expires: u64,
}

impl KeptCert {
    /// Which of a key's certificates is kept, the highest: the earliest first issue, so none raises the key's rank, and then
    /// **the latest end**, so a renewed certificate takes the place of the one it renews before that one ends
    /// ([`stands_over`](mycelium_core::tls::stands_over), which the owner publishes by).
    fn stands(&self) -> (std::cmp::Reverse<u64>, u64, u64) {
        (std::cmp::Reverse(self.issued.0), self.expires, self.issued.1)
    }
}

/// What an anchor keeps: its certificates, at most [`KEPT_CERTS_PER_ANCHOR`].
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub(crate) struct KeptAnchor {
    certs: Vec<KeptCert>,
}

impl KeptAnchor {
    /// The anchor's rank: when its key was first certified (a certificate made again never raises it).
    fn rank(&self) -> Option<u64> {
        self.certs.iter().map(|c| c.issued.0).min()
    }

    /// Keep `cert`: it replaces the kept certificate of the same issuer when it stands over it, joins when there is room, and
    /// otherwise replaces the kept one it stands over most.
    /// Returns whether it is now kept and was not before.
    fn keep(&mut self, cert: KeptCert) -> bool {
        if let Some(same) = self.certs.iter_mut().find(|c| c.issuer == cert.issuer) {
            if cert.stands() > same.stands() || (cert.der == same.der && same.judged != cert.judged) {
                let new = cert.der != same.der;
                *same = cert;
                return new;
            }
            return false;
        }
        if self.certs.len() < KEPT_CERTS_PER_ANCHOR {
            self.certs.push(cert);
            return true;
        }
        if let Some(least) = self.certs.iter_mut().min_by_key(|c| c.stands())
            && cert.stands() > least.stands()
        {
            *least = cert;
            return true;
        }
        false
    }
}

/// The kept-anchor journal's bookkeeping (I2, R4; #805's review F2 and its confirm round N1–N3), shared with the
/// spawned appends. Durability is tracked **per certificate**: a certificate is journaled (its append durable), in flight,
/// or neither — never offered, refused by the budget, or failed and waiting out its backoff. A caller waits for the
/// certificates it cares about ([`IdentityLedger::anchors_durable_for`]), whichever fold started their appends, so an
/// append in flight before the caller began is waited for too, and a later append finishing first satisfies nothing.
/// Bounded: one entry per kept certificate in each map, and kept certificates are bounded by the anchors' caps.
#[derive(Default)]
struct AppendTally {
    /// The next sequence number an append takes (the test hooks name appends by it).
    next: AtomicU64,
    /// Failed certificates: consecutive failures and the wall-clock ms before which no retry is made (N3's backoff).
    retry: papaya::HashMap<(NodeId, [u8; 32]), (u32, u64)>,
    /// Certificates whose refusal (budget, or not handed over) was already warned and counted: once per certificate.
    refused_noted: papaya::HashSet<(NodeId, [u8; 32])>,
    /// Kept certificates whose append is in flight, per node, by digest.
    inflight: papaya::HashMap<NodeId, HashSet<[u8; 32]>>,
    /// Kept certificates journaled durably (read at start, and appended since), per node, by digest.
    journaled: papaya::HashMap<NodeId, HashSet<[u8; 32]>>,
    journaled_total: AtomicUsize,
    notify: tokio::sync::Notify,
    /// Test hooks (#805's review F2): hold the append numbered `hold_plus1 - 1` until `gate` is notified, and fail the
    /// one numbered `fail_plus1 - 1`. `0` holds and fails nothing.
    #[cfg(test)]
    hold_plus1: AtomicU64,
    /// Hold the append numbered `hold_settled_plus1 - 1` once the journal has acknowledged it, before it is settled.
    #[cfg(test)]
    hold_settled_plus1: AtomicU64,
    #[cfg(test)]
    gate: tokio::sync::Notify,
    #[cfg(test)]
    fail_plus1: AtomicU64,
    /// Panic the append task numbered `panic_plus1 - 1` before it appends.
    #[cfg(test)]
    panic_plus1: AtomicU64,
    /// A test's plant, run by `journal_anchor` between its first budget reads and its decision to refuse — where an
    /// append may settle or fail.
    #[cfg(test)]
    between_budget_reads: arc_swap::ArcSwapOption<Box<dyn Fn() + Send + Sync>>,
}

/// One kept-anchor append, settled exactly once: by [`SettleAppend::finish`] with its result, or — if the task panics
/// or is dropped before that — as **failed** on drop. Either way the certificate leaves the in-flight set and the
/// waiters are woken, so `anchors_durable_for` always answers and a later fold retries a failure.
struct SettleAppend {
    tally: Arc<AppendTally>,
    node: NodeId,
    digest: [u8; 32],
    failed: Arc<AtomicU64>,
    done: bool,
}

impl SettleAppend {
    fn finish(&mut self, ok: bool) {
        if self.done {
            return;
        }
        self.done = true;
        let key = (self.node.clone(), self.digest);
        if ok {
            if set_edit(&self.tally.journaled, &self.node, self.digest, true) {
                self.tally.journaled_total.fetch_add(1, Ordering::Relaxed);
            }
            self.tally.retry.pin().remove(&key);
            self.tally.refused_noted.pin().remove(&key);
        } else {
            self.failed.fetch_add(1, Ordering::Relaxed);
            let at = mycelium_core::sim_seam::wall_now_ms();
            self.tally.retry.pin().compute(key, |existing| {
                let n = existing.map_or(0, |(_, (n, _))| *n).saturating_add(1);
                let backoff = 1_000u64 << (n - 1).min(6);
                papaya::Operation::Insert::<_, ()>((n, at.saturating_add(backoff)))
            });
        }
        set_edit(&self.tally.inflight, &self.node, self.digest, false);
        self.tally.notify.notify_waiters();
    }
}

impl Drop for SettleAppend {
    fn drop(&mut self) {
        self.finish(false);
    }
}

fn set_edit(map: &papaya::HashMap<NodeId, HashSet<[u8; 32]>>, node: &NodeId, digest: [u8; 32], insert: bool) -> bool {
    let mut changed = false;
    map.pin().compute(node.clone(), |existing| {
        let mut set = existing.map(|(_, s)| s.clone()).unwrap_or_default();
        changed = if insert { set.insert(digest) } else { set.remove(&digest) };
        if changed { papaya::Operation::Insert(set) } else { papaya::Operation::Abort(()) }
    });
    changed
}

/// The kept-anchor journal's compaction state ([`IdentityLedger::compact_anchor_journal`]).
#[derive(Default)]
pub(crate) struct Compaction {
    /// Journaled anchor records compactions removed because this node no longer kept their certificates.
    pub(crate) removed: AtomicU64,
    /// Compactions that failed (the journal stood as it was; a later one tries again).
    pub(crate) failed: AtomicU64,
    /// A compaction the budget asked for is running or queued: one at a time from that path.
    spawned: AtomicBool,
    /// No budget-triggered compaction before this wall-clock ms.
    not_before: AtomicU64,
    /// A test's plant, run by the compaction between its first look at a dead record and taking it off the
    /// journaled set — where a fold may keep the certificate again.
    #[cfg(test)]
    pub(super) between_looks: arc_swap::ArcSwapOption<BetweenLooks>,
}

#[cfg(test)]
type BetweenReads = Box<dyn Fn(&NodeId) + Send + Sync>;

#[cfg(test)]
pub(super) type BetweenLooks = Box<dyn Fn(&NodeId, &[u8]) + Send + Sync>;

type AnchorsSeen = papaya::HashMap<NodeId, HashMap<[u8; 32], KeptAnchor>>;

/// Whether [`IdentityLedger::restore_anchor`] would take `der` back at a start. A record it would not take is not a
/// compaction's to judge (a newer binary may have written it): it is kept as it is.
fn restorable(der: &[u8]) -> bool {
    // The journal's unit tests keep eight-byte stand-ins for certificates.
    #[cfg(test)]
    if der.len() == 8 {
        return true;
    }
    NodeRecord::parse(der).is_ok_and(|r| mycelium_core::tls::cert_issuer_der(r.cert).is_some())
}

fn in_set(map: &papaya::HashMap<NodeId, HashSet<[u8; 32]>>, n: &NodeId, d: &[u8; 32]) -> bool {
    map.pin().get(n).is_some_and(|s| s.contains(d))
}

/// Whether the journal holds, durably, a certificate `n`'s anchors keep now: then a restart re-creates `n`'s entry
/// from a record that will still be there, and `n`'s dead records are not needed as its memory.
fn anchored_on_disk(seen: &AnchorsSeen, tally: &AppendTally, n: &NodeId) -> bool {
    let journaled = tally.journaled.pin();
    let Some(on_disk) = journaled.get(n) else { return false };
    seen.pin().get(n).is_some_and(|m| m.values().flat_map(|a| a.certs.iter()).any(|c| on_disk.contains(&c.digest)))
}

/// One compaction of the identity journal `j`; how many records it removed.
///
/// # What a record is for, and so which may go
///
/// An `Anchor` record is read once, at a start ([`IdentityLedger::restore_anchor`]), and three things are rebuilt
/// from it and from nothing else: (1) **the peer's entry** in `anchors_seen` — the memory that this node once anchored
/// the peer, which is what makes a peer with no anchor left trust nothing instead of reading as legacy
/// (`refresh_once`, `nodes_with_records`); (2) **the kept certificate**, with its rank; (3) **the journaled set**, which
/// the budget counts and `anchors_durable_for` answers from. A dead record — one whose certificate this node no
/// longer keeps — carries nothing of (2), and removing it is what (3) is compacted for. It may still carry (1): when
/// it is the last record of a peer. So, per record, in the journal's order:
///
/// - a `Counted` revocation: **kept** unless the ones that took its place are on disk ([`EndedKeys::keeps`]);
/// - otherwise not an `Anchor`, undecodable, its node unparseable, or its certificate one this binary would not restore: **kept**;
/// - its certificate kept now, or its append still in flight: **kept** (once: a duplicate is left out);
/// - dead, and the journal holds no kept certificate of that peer: **the first such record is kept** as the peer's
///   memory (the others go); it leaves at a later compaction, once a kept certificate of the peer is journaled;
/// - dead otherwise: **removed**.
///
/// # "Never believes one durable that is not"
///
/// `journaled` must never name a certificate the file under the journal's name does not hold. Four things move:
/// an append (handed to the writer, then **settled**: put on `journaled`, then taken off `inflight`), a rewrite (this
/// closure, run by the writer between appends), and the fold changing what is kept. The closure looks, takes the
/// record off `journaled`, **looks again**, and only then leaves the frame out:
///
/// - *Appended, not yet settled, and no longer kept* (the frame is in the file, `journaled` does not have it yet): the
///   record is in flight at the first look, so the frame is kept, and the settle that follows is true.
/// - *Settled between the two halves of the first look*: either `inflight` still has it (kept), or the settle is
///   complete and `journaled` has it, and it is taken off before its frame is left out.
/// - *Kept again between the first look and the take-off* (the fold sees it on `journaled` and appends nothing): the
///   second look sees it kept, puts it back and keeps the frame.
/// - *Kept again after the take-off*: `journaled` no longer has it, so the fold appends it; the append is in flight or
///   the certificate is kept at the second look (the frame is kept, the append adds a duplicate a later compaction
///   leaves out), or it comes after the second look and lands in the new file, behind the rewrite.
/// - *The rewrite fails before its rename*: the file is unchanged and what was taken off is put back.
/// - *The rewrite ends in an error after its rename, or its answer is lost*: what was taken off stays off, and a
///   restart rebuilds `journaled` from the file. Only the error poisons the writer, which then refuses appends until a
///   reopen; a lost answer (`DeliveryUnknown`) or a full queue (`Saturated`) does not.
///
/// Between the take-off and the second look the node may believe un-journaled a record that is on disk; that answer
/// is `false`, and a caller that waits for durability waits or retries. No interleaving leaves it believing the reverse.
/// The same direction holds for a duplicate of the record kept as a peer's memory: the second copy is dead, is taken
/// off `journaled` and left out, while the first stays on disk — un-journaled by the node's count, and on disk.
async fn compact(j: Arc<super::journal::Journal>, seen: Arc<AnchorsSeen>, tally: Arc<AppendTally>, ended: Arc<EndedKeys>, state: Arc<Compaction>) -> u64 {
    let mut written: HashSet<(String, [u8; 32])> = HashSet::new();
    // Peers whose one dead record this pass kept as their memory.
    let mut remembered: HashSet<NodeId> = HashSet::new();
    // What the choice took off the journaled set, so a rewrite that changed nothing can put it back.
    let taken: Arc<papaya::HashSet<(NodeId, [u8; 32])>> = Arc::default();
    let (taken_in, tally_in) = (Arc::clone(&taken), Arc::clone(&tally));
    #[cfg(test)]
    let state_in = Arc::clone(&state);
    let ended_in = Arc::clone(&ended);
    let keep: super::journal::KeepRecord = Box::new(move |bytes: &[u8]| {
        let (node, der) = match mycelium_core::serde_fixint::from_slice::<JournalEntry>(bytes) {
            Ok(JournalEntry::Anchor { node, der }) => (node, der),
            Ok(JournalEntry::Counted { node, path, bytes }) => return ended_in.keeps(&node, &path, &bytes),
            _ => return true,
        };
        let Ok(n) = node.parse::<NodeId>() else { return true };
        if !restorable(&der) {
            return true;
        }
        let digest: [u8; 32] = sha256(&der);
        let needed = || {
            seen.pin().get(&n).is_some_and(|m| m.values().any(|a| a.certs.iter().any(|c| *c.der == *der))) || in_set(&tally_in.inflight, &n, &digest)
        };
        if needed() {
            // One record per kept certificate: a duplicate (a retried append whose first copy did land) is left out.
            return written.insert((node, digest));
        }
        // The last memory that this peer was anchored: a restart must find it, or the peer reads as legacy.
        if !anchored_on_disk(&seen, &tally_in, &n) && !remembered.contains(&n) {
            remembered.insert(n);
            return true;
        }
        #[cfg(test)]
        if let Some(plant) = state_in.between_looks.load_full() {
            plant(&n, &der);
        }
        let was_journaled = set_edit(&tally_in.journaled, &n, digest, false);
        if was_journaled {
            tally_in.journaled_total.fetch_sub(1, Ordering::Relaxed);
        }
        if needed() {
            if was_journaled && set_edit(&tally_in.journaled, &n, digest, true) {
                tally_in.journaled_total.fetch_add(1, Ordering::Relaxed);
            }
            return written.insert((node, digest));
        }
        if was_journaled {
            taken_in.pin().insert((n, digest));
        }
        false
    });
    use super::journal::RewriteOutcome;
    match j.rewrite(keep).await {
        Ok(RewriteOutcome::Unchanged(why)) => {
            // The journal is exactly what it was, so every record taken off the journaled set is still on disk: put
            // them back, or the budget would stop counting records the file still holds and nothing would compact them.
            for (n, digest) in taken.pin().iter() {
                if set_edit(&tally.journaled, n, *digest, true) {
                    tally.journaled_total.fetch_add(1, Ordering::Relaxed);
                }
            }
            state.failed.fetch_add(1, Ordering::Relaxed);
            tracing::warn!(error = %why, "identity journal: a compaction failed before its rename; the journal is as it was and a later one tries again");
            0
        }
        Ok(RewriteOutcome::Done(done)) => {
            if done.dropped > 0 {
                state.removed.fetch_add(done.dropped, Ordering::Relaxed);
                tracing::info!(removed = done.dropped, kept = done.kept, "identity journal: compacted; anchors this node no longer keeps stop counting against the kept-anchor budget");
            }
            done.dropped
        }
        Err(e) => {
            state.failed.fetch_add(1, Ordering::Relaxed);
            // Which file the journal is now is not known here (the rename may have happened). Only a `Failed` answer
            // poisoned the writer, which then refuses appends until a reopen; a lost answer (`DeliveryUnknown`, the
            // rewrite past `ACK_TIMEOUT`) or a full queue (`Saturated`) leaves it appending. What was taken off the
            // journaled set stays off: this node may believe a record un-journaled that is on disk, never one durable
            // that is not.
            tracing::warn!(error = %e, "identity journal: a compaction did not finish or its answer was lost; if the writer failed it refuses appends until the journal is reopened, and a restart reads what it holds");
            0
        }
    }
}

/// A certificate offered to `node`'s anchors by a fold: judged under the roots generation `judged`.
pub(crate) struct Offered {
    key: [u8; 32],
    cert: KeptCert,
}

/// What this node keeps between folds (post-360 plan row Q). Papaya and atomics, but for two locks with lock-order
/// rows: `identity_owner` and `own_lock`; the fold itself is single-flight (`running` / `again`).
#[derive(Default)]
pub(crate) struct IdentityLedger {
    /// Every anchored key this node keeps, per node, **with its certificates** (identity-and-lifecycle I2, R4): an
    /// anchor is removed only when its kept certificates fail the current roots, never because its record left the
    /// store — so hiding a record demotes no node, in-process or (journaled, under `[persistence]`) across a restart.
    /// A node's entry, once made, stays when it is empty: a node that had standing and lost it trusts nothing
    /// (fails closed; #796's review, must-address 7), never reverting to legacy.
    /// Shared (`Arc`) with the journal's compaction, which asks it record by record what this node still keeps.
    anchors_seen: Arc<AnchorsSeen>,
    /// Anchor appends handed to the journal, and those finished — what [`IdentityLedger::anchors_durable`] waits on.
    anchor_tally: Arc<AppendTally>,
    /// Kept certificates the journal could not take (budget full, or a failed append): kept in memory only.
    pub(crate) anchor_journal_refused: AtomicU64,
    /// Kept certificates dropped because they no longer verify against this node's roots (I2, R4).
    pub(crate) anchors_dropped: AtomicU64,
    /// Kept-anchor appends that failed (each is tried again by a later fold).
    pub(crate) anchor_append_failed: Arc<AtomicU64>,
    /// The kept-anchor journal's compaction: its counters and its one-at-a-time flag, shared with the task the budget
    /// spawns (the maintainer's decision of 2026-11-17).
    pub(crate) compaction: Arc<Compaction>,
    /// **The one owner of this node's identity and roots** (identity-and-lifecycle I2, #796's review must-address 8):
    /// `rotate_identity` holds it from building its material to activating it — across its propagation wait — and a
    /// change of roots (`GossipAgent::change_roots`) holds it for its whole run, so the roots never change between a
    /// rotation's publish and its cutover. Before, a change of roots in that wait made `activate` refuse the rotation
    /// after its new key had been published and saved. A `tokio` mutex, held across `.await`; it is taken before
    /// `NodeTls::activate_lock` and never while holding another lock (lock-order table, `IdentityLedger::identity_owner`).
    pub(crate) identity_owner: tokio::sync::Mutex<()>,
    /// The journal of counted revocations, when persistence is configured. Swappable so shutdown can
    /// release it (and its ownership lock) for an agent restarted over the same directory.
    journal: arc_swap::ArcSwapOption<super::journal::Journal>,
    /// The keys each node has ended, as far as this node ever counted, and the records that say so.
    ended: Arc<EndedKeys>,
    /// Nodes whose journal budget is full: they trust only their newest anchored key.
    pub(crate) saturated: papaya::HashSet<NodeId>,
    /// This node's own records, which it republishes when they are missing or overwritten.
    own_records: papaya::HashMap<String, Vec<u8>>,
    /// Orders this node's own-record writes ([`IdentityLedger::publish_own`], [`IdentityLedger::own`]) against
    /// [`republish_own`]'s compare-and-write, so a republish never writes back a record this node has just replaced at
    /// the same path. Before, `change_roots` wrote its new certificate record and then registered it: a republish
    /// between the two (the identity watcher, woken by the write) wrote the old certificate back over it — or, having
    /// read the old registration just before, after both. Under it only the KV store's own apply (`kv_get`, `kv_set`,
    /// reaching `apply_and_notify` and row 7's leaf); never held across an `.await` (lock-order table).
    own_lock: std::sync::Mutex<()>,
    /// What the checks of each node's revocation records said: `None` for one its pair did not sign.
    pub(super) judged_records: RecordMemory<Verdict>,
    /// Records wait to be checked: the identity watcher folds again as soon as it has rested.
    pub(crate) more: tokio::sync::Notify,
    /// What was last said about this node's own certificate ([`super::renewal`]).
    pub(crate) certificate_said: super::renewal::Said,
    /// Test only: how long the identity watcher has worked.
    #[cfg(test)]
    pub(crate) watcher_busy_ns: AtomicU64,
    /// What the fleet's authorities said that stands ([`super::standing`]).
    pub(crate) standing: super::standing::Standing,
    /// The keys the fleet's CA ended ([`super::ca_ended`]).
    pub(crate) ca_ended: super::ca_ended::CaEnded,
    /// The highest stamp this node has signed under each of its keys, on disk ([`super::signed_stamps`]).
    pub(crate) signed_stamps: arc_swap::ArcSwapOption<super::signed_stamps::SignedStamps>,
    /// The roles and clearance this process last advertised, said again under a new key.
    #[cfg(feature = "compliance")]
    pub(crate) role_claim: arc_swap::ArcSwapOption<(Vec<Arc<str>>, u8)>,
    /// The CA check and parse per distinct certificate (by SHA-256), bounded by [`CERT_CACHE_MAX`],
    /// each verdict tagged with the roots generation it was judged under (identity-and-lifecycle I2,
    /// R4): a verdict of an older generation is a miss.
    /// Each verdict also stands only while the clock is on the same side of the certificate's dates ([`CertSpan`]): an expiry is
    /// judged in-process as a restart judges it (I2, #805's review F3), and a clock that was wrong leaves no refusal behind.
    /// And what was found of its endorsement, for a pass that meets it here first ([`IdentityLedger::endorsed`]).
    cert_cache: papaya::HashMap<[u8; 32], CachedCert>,
    /// Whether each record's endorsement is genuine, and under which CA keys. `cert_cache` answers under one roots
    /// generation; this holds across them, so a change of roots costs the chains and no signature of a CA's.
    pub(crate) endorsed: RecordMemory<EndorsementVerdict>,
    /// The fold runs one at a time, and answers tickets ([`fold_ticket`], [`refresh_answers`]).
    fold: super::single_flight::SingleFlight,
    /// A test's plant, run for each node of a fleet-wide fold after the store was read and before the node is judged.
    #[cfg(test)]
    pub(crate) between_reads: arc_swap::ArcSwapOption<BetweenReads>,
    /// Test only: walks over the store for certificate records and revocations.
    #[cfg(test)]
    pub(crate) store_walks: AtomicU64,
    /// Held while one node's records are judged and its standing published ([`judge_under`]).
    judging: std::sync::Mutex<()>,
    /// A test's plant, run at the start of every fold (the livelock test slows the fold with it).
    #[cfg(test)]
    pub(crate) fold_plant: arc_swap::ArcSwapOption<Box<dyn Fn() + Send + Sync>>,
    /// A test's plant: the value this node's connections begin with in place of its certificate record.
    #[cfg(test)]
    pub(crate) first_record_plant: arc_swap::ArcSwapOption<Vec<u8>>,
    /// Certificate records whose issuance was past `wall_now_ms` plus the skew bound when judged.
    pub(crate) cert_future: AtomicU64,
    /// Distinct certificate records refused: not a certificate with the fleet CA's endorsement of its key pair, or not one
    /// valid under this node's roots.
    pub(crate) cert_refused: AtomicU64,
    /// Those already counted, by digest: a record is judged again at every fold, and counted once. Emptied when full.
    refused_seen: papaya::HashSet<[u8; 32]>,
    /// When a refused record was last named in the log, on the monotonic clock, ns; 0 for never.
    refused_named_at: AtomicU64,
    /// Test only: how many certificates a fold asked about, cached or not: what a record that carries many costs.
    #[cfg(test)]
    pub(crate) certs_asked: AtomicU64,
    /// Test only: how many endorsements were checked, each a verification of a CA's signature.
    #[cfg(test)]
    pub(crate) endorsements_checked: AtomicU64,
    /// Test only: how many revocations' signatures were checked, the nodes' own and the CA's.
    #[cfg(test)]
    pub(crate) revocations_checked: AtomicU64,
    /// Records skipped because a per-node or per-key cap was full.
    pub(crate) over_cap: AtomicU64,
    /// Counted revocations the journal could not take (full, or a failed append).
    pub(crate) journal_refused: AtomicU64,
}

impl std::fmt::Debug for IdentityLedger {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("IdentityLedger").field("nodes", &self.anchors_seen.len()).finish()
    }
}

impl IdentityLedger {
    /// Load the journal at `path` and open it for appends. Run once at start, before the first fold.
    pub(crate) fn open_journal(&self, path: &std::path::Path) -> std::io::Result<()> {
        self.open_journal_with(path, |p| super::journal::Journal::open(p, "identity/revocations"))
    }

    /// [`Self::open_journal`] over a journal whose next compaction stops as a crash would (the crash-window tests).
    #[cfg(test)]
    pub(super) fn open_journal_crashing_for_test(&self, path: &std::path::Path, at: u8) -> std::io::Result<()> {
        let crash = Arc::new(std::sync::atomic::AtomicU8::new(at));
        self.open_journal_with(path, |p| super::journal::Journal::open_with_crash(p, "identity/revocations", crash, None))
    }

    fn open_journal_with(
        &self,
        path: &std::path::Path,
        open: impl FnOnce(&std::path::Path) -> std::io::Result<Arc<super::journal::Journal>>,
    ) -> std::io::Result<()> {
        let existing = if path.exists() { super::journal::read_journal(path)? } else { Vec::new() };
        for bytes in existing {
            match mycelium_core::serde_fixint::from_slice::<JournalEntry>(&bytes) {
                Ok(JournalEntry::Counted { node, path, bytes }) => {
                    if let Ok(n) = node.parse::<NodeId>()
                        && let Some(c) = candidate(&n, &path, &bytes)
                    {
                        self.ended.add(&n, Counted::of(&c, true));
                    }
                }
                Ok(JournalEntry::Saturated { node }) => {
                    if let Ok(n) = node.parse::<NodeId>() {
                        self.saturated.pin().insert(n);
                    }
                }
                Ok(JournalEntry::Anchor { node, der }) => {
                    if let Ok(n) = node.parse::<NodeId>() {
                        self.restore_anchor(&n, der);
                    }
                }
                Ok(JournalEntry::EndedByCa { bytes }) => {
                    if let Ok(r) = mycelium_core::tls::ca_revocation::SignedCaRevocation::decode(&bytes) {
                        self.ca_ended.add(&r, true);
                    }
                }
                Ok(JournalEntry::Standing { bytes }) => self.standing.restore(bytes),
                Err(_) => tracing::warn!(journal = %path.display(), "revocation journal: an entry did not decode; skipped"),
            }
        }
        let j = open(path)?;
        self.journal.store(Some(j));
        Ok(())
    }

    /// The journal, while it is open.
    #[cfg(feature = "compliance")]
    pub(crate) fn journal(&self) -> Option<Arc<super::journal::Journal>> {
        self.journal.load_full()
    }

    /// Release the journal (shutdown, or a refused start): its ownership lock goes with the last handle — returned, so
    /// a caller can wait for an append still holding one to finish (#1069).
    pub(crate) fn close_journal(&self) -> Option<Arc<super::journal::Journal>> {
        self.journal.swap(None)
    }

    /// Take a journaled kept certificate back at start, **unjudged**: the first fold judges it against the roots this
    /// process has, so a restart in a later phase than the journal's drops what no longer verifies.
    fn restore_anchor(&self, node: &NodeId, der: Vec<u8>) {
        let Some((key, cert)) = kept(&der, UNJUDGED) else { return };
        let digest: [u8; 32] = sha256(&der);
        if set_edit(&self.anchor_tally.journaled, node, digest, true) {
            self.anchor_tally.journaled_total.fetch_add(1, Ordering::Relaxed);
        }
        self.anchors_seen.pin().compute(node.clone(), |existing| {
            let mut m = existing.map(|(_, m)| m.clone()).unwrap_or_default();
            m.entry(key).or_default().keep(cert.clone());
            papaya::Operation::Insert::<_, ()>(m)
        });
    }

    /// The sequence number the next kept-anchor append will take (the test hooks name appends by it).
    #[cfg(test)]
    pub(super) fn anchor_mark(&self) -> u64 {
        self.anchor_tally.next.load(Ordering::Acquire)
    }

    /// Every certificate this node keeps as an anchor, by node and digest — what `change_roots` waits on.
    #[cfg_attr(not(test), allow(dead_code))] // its caller, `change_roots`, has none outside the tests until PR 2b
    pub(crate) fn kept_certs(&self) -> Vec<(NodeId, [u8; 32])> {
        self.anchors_seen.pin().iter().flat_map(|(n, m)| {
            m.values().flat_map(|a| a.certs.iter()).map(|c| (n.clone(), c.digest)).collect::<Vec<_>>()
        }).collect()
    }

    /// Wait until each of `certs` is **settled** — journaled durably, or not in flight (refused by the budget, failed and
    /// backing off, or never offered) — and answer whether every one is journaled (identity-and-lifecycle I2, R4: the
    /// kept certificates are durable before the Narrowed phase is persisted; #805's review F2 and N1). Per certificate,
    /// whichever fold started its append: one in flight before the caller began is waited for, and a later append
    /// finishing first satisfies nothing. With no journal there is nothing to wait for and the anchors are in memory
    /// only, which is `true`: durability across a restart is stated under `[persistence]`.
    #[cfg_attr(not(test), allow(dead_code))]
    pub(crate) async fn anchors_durable_for(&self, certs: &[(NodeId, [u8; 32])]) -> bool {
        if self.journal.load().is_none() {
            return true;
        }
        let t = Arc::clone(&self.anchor_tally);
        let has = |m: &papaya::HashMap<NodeId, HashSet<[u8; 32]>>, n: &NodeId, d: &[u8; 32]| m.pin().get(n).is_some_and(|s| s.contains(d));
        loop {
            let notified = t.notify.notified();
            tokio::pin!(notified);
            notified.as_mut().enable();
            if !certs.iter().any(|(n, d)| has(&t.inflight, n, d)) {
                return certs.iter().all(|(n, d)| has(&t.journaled, n, d));
            }
            notified.await;
        }
    }

    /// How many of `node`'s journaled anchor records a compaction would remove: those naming a certificate this node
    /// no longer keeps and has no append in flight for, less the one a peer with nothing kept on disk retains as its
    /// memory. With `node` `None`, over every node.
    fn dead_journaled(&self, node: Option<&NodeId>) -> usize {
        let dead_of = |n: &NodeId, set: &HashSet<[u8; 32]>| {
            let kept: HashSet<[u8; 32]> = self.anchors_seen.pin().get(n).map(|m| m.values().flat_map(|a| a.certs.iter()).map(|c| c.digest).collect()).unwrap_or_default();
            let dead = set.iter().filter(|d| !kept.contains(*d) && !in_set(&self.anchor_tally.inflight, n, d)).count();
            // A peer with no kept certificate journaled keeps one dead record as its memory ([`compact`]).
            if set.iter().any(|d| kept.contains(d)) { dead } else { dead.saturating_sub(1) }
        };
        let journaled = self.anchor_tally.journaled.pin();
        match node {
            Some(n) => journaled.get(n).map_or(0, |set| dead_of(n, set)),
            None => journaled.iter().map(|(n, set)| dead_of(n, set)).sum(),
        }
    }

    /// How many of `node`'s certificates this node still keeps are journaled or in flight: what §120's "keeps more than
    /// the budget at once" counts ([`Self::journal_anchor`] refuses only when this meets the budget).
    fn kept_held(&self, node: &NodeId) -> usize {
        let kept: HashSet<[u8; 32]> = self.anchors_seen.pin().get(node).map(|m| m.values().flat_map(|a| a.certs.iter()).map(|c| c.digest).collect()).unwrap_or_default();
        let t = &self.anchor_tally;
        let mut held: HashSet<[u8; 32]> = t.journaled.pin().get(node).cloned().unwrap_or_default();
        held.extend(t.inflight.pin().get(node).cloned().unwrap_or_default());
        held.iter().filter(|d| kept.contains(*d)).count()
    }

    /// **Compact the kept-anchor journal** (identity-and-lifecycle I2; the maintainer's decision of 2026-11-17: the
    /// budget of [`ANCHOR_JOURNAL_PER_NODE`] applies to the anchors a node keeps **now**, not to every one it ever
    /// kept). Every journaled `Anchor` record whose certificate this node no longer keeps is left out of a rewritten
    /// journal ([`Journal::rewrite`](super::journal::Journal::rewrite): new file, fsync, rename, directory fsync), and
    /// stops counting against the budget; counted revocations, saturation marks, records this binary cannot decode
    /// or would not restore, and **the last record of a peer this node keeps nothing of** are kept as they are
    /// ([`compact`] states which record may go and why). Returns how many records it removed; `0` with no journal, nothing to remove, or a failure
    /// (counted, the journal as it was).
    ///
    /// The choice is made inside the journal's writer, against what this node keeps at that moment. A record is taken
    /// off the journaled set **before** its frame is left out, never after: between the two this node may believe a
    /// certificate un-journaled that is still on disk (it is appended again, and a duplicate is read once), but never
    /// believes one durable that is not.
    pub(crate) async fn compact_anchor_journal(&self) -> u64 {
        let Some(j) = self.journal.load_full() else { return 0 };
        if self.dead_journaled(None) == 0 {
            return 0;
        }
        compact(j, Arc::clone(&self.anchors_seen), Arc::clone(&self.anchor_tally), Arc::clone(&self.ended), Arc::clone(&self.compaction)).await
    }

    /// The budget met a journal holding records of anchors this node no longer keeps: compact it off the fold's
    /// thread, one at a time, and let the next fold offer the certificate again. A failed compaction backs off a minute.
    fn spawn_compaction(&self, j: Arc<super::journal::Journal>) {
        let c = Arc::clone(&self.compaction);
        if mycelium_core::sim_seam::wall_now_ms() < c.not_before.load(Ordering::Acquire) {
            return;
        }
        let Ok(rt) = tokio::runtime::Handle::try_current() else { return };
        if c.spawned.swap(true, Ordering::AcqRel) {
            return;
        }
        let (seen, tally, ended) = (Arc::clone(&self.anchors_seen), Arc::clone(&self.anchor_tally), Arc::clone(&self.ended));
        rt.spawn(async move {
            // Cleared on every exit — a panic, or the task dropped at a runtime's shutdown, included — so a budget
            // check after it can spawn the next compaction (#822's review: the guard).
            struct Spawned(Arc<Compaction>);
            impl Drop for Spawned {
                fn drop(&mut self) {
                    self.0.spawned.store(false, Ordering::Release);
                }
            }
            let _spawned = Spawned(Arc::clone(&c));
            let failed_before = c.failed.load(Ordering::Relaxed);
            compact(j, seen, tally, ended, Arc::clone(&c)).await;
            if c.failed.load(Ordering::Relaxed) != failed_before {
                c.not_before.store(mycelium_core::sim_seam::wall_now_ms().saturating_add(60_000), Ordering::Release);
            }
        });
    }

    /// Count and warn a refused certificate record, once for each.
    fn refuse_record(&self, digest: &[u8; 32], why: mycelium_core::tls::NodeRecordError) {
        let seen = self.refused_seen.pin();
        if seen.len() >= CERT_CACHE_MAX {
            seen.clear();
        }
        if seen.insert(*digest) {
            self.cert_refused.fetch_add(1, Ordering::Relaxed);
            // Any member can write such records: named once a minute, counted each.
            let now = mycelium_core::sim_seam::mono_now_ns();
            let last = self.refused_named_at.load(Ordering::Relaxed);
            if last != 0 && now.saturating_sub(last) < 60_000_000_000 {
                return;
            }
            self.refused_named_at.store(now.max(1), Ordering::Relaxed);
            tracing::warn!(reason = why.code(), record = %hex32(digest), "a node's certificate record is refused: {why}. It counts for nothing (identity_cert_refused)");
        }
    }

    /// Count and warn a refusal once per certificate (N3).
    fn refuse_once(&self, node: &NodeId, digest: [u8; 32], why: &str) {
        if self.anchor_tally.refused_noted.pin().insert((node.clone(), digest)) {
            self.anchor_journal_refused.fetch_add(1, Ordering::Relaxed);
            tracing::warn!(%node, "identity journal: {why}; this anchor is kept in this process only");
        }
    }

    /// Journal a kept certificate of `node`'s, within the anchors' own budget. Held in memory first (the caller has
    /// merged it), then handed to the journal: the store-then-WAL order. A certificate already journaled or in flight
    /// is left; one this cannot hand to the journal (no runtime, an encode failure) is counted, and the next fold tries
    /// it again (#805's review F2).
    #[cfg(test)]
    fn journal_anchor(&self, node: &NodeId, der: &[u8]) {
        self.journal_record(node, der, sha256(der));
    }

    /// [`Self::journal_anchor`] with the digest of `der`, which the caller keeps with it.
    fn journal_record(&self, node: &NodeId, der: &[u8], digest: [u8; 32]) {
        let Some(j) = self.journal.load_full() else { return };
        let t = &self.anchor_tally;
        let held = |m: &papaya::HashMap<NodeId, HashSet<[u8; 32]>>| m.pin().get(node).map_or(0, |s| s.len());
        if t.journaled.pin().get(node).is_some_and(|s| s.contains(&digest)) || t.inflight.pin().get(node).is_some_and(|s| s.contains(&digest)) {
            return;
        }
        let (node_full, all_full) = (held(&t.journaled) + held(&t.inflight) >= ANCHOR_JOURNAL_PER_NODE, t.journaled_total.load(Ordering::Relaxed) >= ANCHOR_JOURNAL_TOTAL);
        if node_full || all_full {
            // The budget is of the anchors kept **now** (the maintainer's decision of 2026-11-17): while the journal
            // holds records of anchors this node dropped, it is compacted and the next fold offers this one again.
            // Only a node keeping more than the budget at once is refused, by name.
            if (node_full && self.dead_journaled(Some(node)) > 0) || (all_full && self.dead_journaled(None) > 0) {
                self.spawn_compaction(j);
                return;
            }
            #[cfg(test)]
            if let Some(plant) = t.between_budget_reads.load_full() {
                plant();
            }
            // Refused only on §120's condition — this node keeps more than the budget **at once** — read afresh here, at
            // the moment of refusing: the peer's certificates journaled or in flight that the node still keeps, or the
            // whole journal full with nothing dead in it. The reads above are separate, and an append settling or
            // failing between them changes what they say. Anything else is room to come: an append of a certificate the
            // node has dropped is still in flight (a slow disk holds appends while the peer rotates past them — #926: a
            // 6 s stall before the journal's first append had eight anchors refused), or one settled since the first
            // read and the next fold compacts it out. Nothing is refused or counted; the next fold offers this one again.
            // Only `anchors_durable_for` answering `false` shows the certificate is not journaled meanwhile.
            let over = (node_full && self.kept_held(node) >= ANCHOR_JOURNAL_PER_NODE)
                || (all_full && t.journaled_total.load(Ordering::Relaxed) >= ANCHOR_JOURNAL_TOTAL && self.dead_journaled(None) == 0);
            if !over {
                tracing::debug!(%node, "identity journal: the kept-anchor budget is full with room to come (an append of a dropped certificate in flight, or one just settled); the next fold offers this anchor again");
                return;
            }
            self.refuse_once(node, digest, &format!("this node keeps more than the kept-anchor budget at once ({ANCHOR_JOURNAL_PER_NODE} per node, {ANCHOR_JOURNAL_TOTAL} in all)"));
            return;
        }
        // N3: a certificate whose append failed is retried only after its backoff (1 s, doubling, at most 64 s).
        let now = mycelium_core::sim_seam::wall_now_ms();
        if t.retry.pin().get(&(node.clone(), digest)).is_some_and(|(_, after)| now < *after) {
            return;
        }
        let entry = JournalEntry::Anchor { node: node.to_string(), der: der.to_vec() };
        let (Ok(bytes), Ok(rt)) = (mycelium_core::serde_fixint::to_vec(&entry), tokio::runtime::Handle::try_current()) else {
            self.refuse_once(node, digest, "a kept anchor could not be handed to the journal (the next fold tries again)");
            return;
        };
        if !set_edit(&t.inflight, node, digest, true) {
            return;
        }
        #[cfg_attr(not(test), allow(unused_variables))]
        let seq = t.next.fetch_add(1, Ordering::AcqRel);
        let tally = Arc::clone(t);
        let node = node.clone();
        let failed_counter = Arc::clone(&self.anchor_append_failed);
        // Settled on every exit: a task that panics, or is dropped at shutdown, would otherwise leave the certificate in
        // flight for good — the wait would never answer and no fold would retry it (#805's confirm round, the last item).
        let mut settle = SettleAppend { tally, node: node.clone(), digest, failed: failed_counter, done: false };
        rt.spawn(async move {
            #[cfg(test)]
            if settle.tally.hold_plus1.load(Ordering::Acquire) == seq + 1 {
                settle.tally.gate.notified().await;
            }
            #[cfg(test)]
            if settle.tally.panic_plus1.load(Ordering::Acquire) == seq + 1 {
                panic!("the test's hook: this append task panics");
            }
            let ok = j.append(bytes).await.map_err(|e| tracing::warn!(error = %e, "identity journal: an anchor append failed; the next fold tries again")).is_ok();
            #[cfg(test)]
            let ok = ok && settle.tally.fail_plus1.load(Ordering::Acquire) != seq + 1;
            #[cfg(test)]
            if settle.tally.hold_settled_plus1.load(Ordering::Acquire) == seq + 1 {
                settle.tally.gate.notified().await;
            }
            settle.finish(ok);
        });
    }

    /// Test hooks on the next appends (#805's review F2): hold append `hold` until [`Self::release_held_for_test`], and
    /// fail append `fail`.
    #[cfg(test)]
    pub(super) fn hook_appends_for_test(&self, hold: Option<u64>, fail: Option<u64>) {
        self.anchor_tally.hold_plus1.store(hold.map_or(0, |h| h + 1), Ordering::Release);
        self.anchor_tally.fail_plus1.store(fail.map_or(0, |f| f + 1), Ordering::Release);
    }

    /// Panic the append task numbered `seq` (the drop guard's test).
    #[cfg(test)]
    pub(super) fn panic_append_for_test(&self, seq: u64) {
        self.anchor_tally.panic_plus1.store(seq + 1, Ordering::Release);
    }

    /// Whether this node holds retry or refusal bookkeeping for `node`'s certificate `der` (the pruning test).
    #[cfg(test)]
    pub(super) fn anchor_bookkeeping_for_test(&self, node: &NodeId, der: &[u8]) -> bool {
        let key = (node.clone(), sha256(der));
        self.anchor_tally.retry.pin().contains_key(&key) || self.anchor_tally.refused_noted.pin().contains(&key)
    }

    /// Forget the retry and refusal bookkeeping of certificates `node` no longer keeps, so each map holds one entry per
    /// **kept** certificate at most (#805's confirm round: §117's bound, exact).
    fn prune_anchor_bookkeeping(&self, node: &NodeId, gone: &[[u8; 32]]) {
        for d in gone {
            let key = (node.clone(), *d);
            self.anchor_tally.retry.pin().remove(&key);
            self.anchor_tally.refused_noted.pin().remove(&key);
        }
    }

    #[cfg(test)]
    pub(super) fn release_held_for_test(&self) {
        self.anchor_tally.gate.notify_waiters();
    }

    /// Whether the journal is open (the shutdown release test, #1069).
    #[cfg(test)]
    pub(super) fn journal_open_for_test(&self) -> bool {
        self.journal.load().is_some()
    }

    /// How many anchor appends have been started (the shutdown release test, #1069).
    #[cfg(test)]
    pub(super) fn appends_started_for_test(&self) -> u64 {
        self.anchor_tally.next.load(Ordering::Acquire)
    }

    /// Whether `node`'s certificate `der` is journaled durably (I2's tests).
    #[cfg(test)]
    pub(super) fn anchor_journaled_for_test(&self, node: &NodeId, der: &[u8]) -> bool {
        let digest: [u8; 32] = sha256(der);
        self.anchor_tally.journaled.pin().get(node).is_some_and(|s| s.contains(&digest))
    }

    /// Keep `der` as `node`'s anchor under `key` without judging it, or stop keeping it (the journal tests, whose
    /// certificates are plain bytes).
    #[cfg(test)]
    pub(super) fn keep_raw_for_test(&self, node: &NodeId, key: [u8; 32], der: &[u8], keep: bool) {
        self.anchors_seen.pin().compute(node.clone(), |existing| {
            let mut m = existing.map(|(_, m)| m.clone()).unwrap_or_default();
            if keep {
                m.entry(key).or_default().certs.push(KeptCert { der: Arc::from(der), digest: sha256(der), issuer: key.to_vec(), issued: (1, 1), judged: UNJUDGED, expires: u64::MAX });
            } else {
                m.remove(&key);
            }
            papaya::Operation::Insert::<_, ()>(m)
        });
    }

    /// Let no budget-triggered compaction start (a test that shows another path compacts).
    #[cfg(test)]
    pub(super) fn block_spawned_compaction_for_test(&self) {
        self.compaction.spawned.store(true, Ordering::Release);
    }

    /// How many anchor records of `node` the journal holds, by this node's bookkeeping.
    #[cfg(test)]
    pub(super) fn anchors_journaled_count_for_test(&self, node: &NodeId) -> usize {
        self.anchor_tally.journaled.pin().get(node).map_or(0, |s| s.len())
    }

    /// How many of `node`'s certificates have an append in flight (the in-flight bound's test).
    #[cfg(test)]
    pub(super) fn anchors_inflight_count_for_test(&self, node: &NodeId) -> usize {
        self.anchor_tally.inflight.pin().get(node).map_or(0, |s| s.len())
    }

    /// How many distinct certificates of `node`'s the journal's file holds as `Anchor` records — what is on disk, read
    /// back, not what an acknowledged compaction counted (#926: a compaction's answer lost to a stalled disk counts
    /// nothing removed, though the rewrite finished).
    #[cfg(test)]
    pub(super) fn anchor_certs_on_disk_for_test(&self, node: &NodeId) -> usize {
        let Some(j) = self.journal.load_full() else { return 0 };
        let name = node.to_string();
        let on_disk: HashSet<[u8; 32]> = super::journal::read_journal(j.path())
            .unwrap()
            .iter()
            .filter_map(|b| match mycelium_core::serde_fixint::from_slice::<JournalEntry>(b) {
                Ok(JournalEntry::Anchor { node, der }) if node == name => Some(sha256(&der)),
                _ => None,
            })
            .collect();
        on_disk.len()
    }

    fn append(&self, entry: JournalEntry) {
        let Some(j) = self.journal.load_full() else { return };
        let Ok(bytes) = mycelium_core::serde_fixint::to_vec(&entry) else { return };
        let Ok(rt) = tokio::runtime::Handle::try_current() else { return };
        rt.spawn(async move {
            if let Err(e) = j.append(bytes).await {
                tracing::warn!(error = %e, "revocation journal: append failed; the revocation still counts in this process");
            }
        });
    }

    /// Append a revocation by the CA, and set `durable` once it is on disk.
    pub(crate) fn journal_ca_record(&self, bytes: Vec<u8>, durable: Arc<AtomicBool>) {
        self.journal_until_durable(&JournalEntry::EndedByCa { bytes }, durable);
    }

    /// The same for a record of an authority.
    pub(crate) fn journal_standing(&self, bytes: Vec<u8>, durable: Arc<AtomicBool>) {
        self.journal_until_durable(&JournalEntry::Standing { bytes }, durable);
    }

    fn journal_until_durable(&self, entry: &JournalEntry, durable: Arc<AtomicBool>) {
        let Some(j) = self.journal.load_full() else { return };
        let (Ok(bytes), Ok(rt)) = (mycelium_core::serde_fixint::to_vec(entry), tokio::runtime::Handle::try_current()) else { return };
        rt.spawn(async move {
            match j.append(bytes).await {
                Ok(_) => durable.store(true, Ordering::Release),
                Err(e) => tracing::warn!(error = %e, "identity journal: a record of the fleet's CA or of an authority was not written; it counts in this process, and a later round tries again"),
            }
        });
    }

    /// Record that this node counted `c` for `node`, and journal it when it says something new: a key not ended before, or an
    /// earlier cut-off. Returns whether it did.
    fn record_counted(&self, node: &NodeId, c: &Candidate) -> bool {
        let counted = Counted::of(c, false);
        let durable = Arc::clone(&counted.durable);
        match self.ended.add(node, counted) {
            Added::Nothing => return false,
            Added::Full => {
                self.journal_refused.fetch_add(1, Ordering::Relaxed);
                if self.saturated.pin().insert(node.clone()) {
                    tracing::warn!(%node, "no room to remember another stolen key of this node: only its newest certified key is trusted from now on");
                    self.append(JournalEntry::Saturated { node: node.to_string() });
                }
                return false;
            }
            Added::New => {}
        }
        let Some(j) = self.journal.load_full() else { return true };
        let entry = JournalEntry::Counted { node: node.to_string(), path: c.path.clone(), bytes: c.bytes.clone() };
        let (Ok(bytes), Ok(rt)) = (mycelium_core::serde_fixint::to_vec(&entry), tokio::runtime::Handle::try_current()) else { return true };
        let appending = Arc::clone(&j);
        rt.spawn(async move {
            match appending.append(bytes).await {
                Ok(_) => durable.store(true, Ordering::Release),
                Err(e) => tracing::warn!(error = %e, "revocation journal: append failed; the revocation still counts in this process"),
            }
        });
        if self.ended.superseded.load(Ordering::Relaxed) >= COMPACT_AFTER {
            self.spawn_compaction(j);
        }
        true
    }

    /// Register one of this node's own records for republishing — a record found in the store (a node that writes it
    /// uses [`Self::publish_own`]). Registered only if the store **still** holds `bytes` when the lock is held: `bytes`
    /// were read before it, and a registration of bytes this node has since replaced at `path` would have
    /// [`republish_own`] write them back. Whether it registered.
    ///
    /// **Start-up only.** Its callers are the start-up scans (`publish_own_certificate`, `adopt_own_revocations`),
    /// which pass bytes they have just read from the store. A caller after start-up that means this node to keep a
    /// record uses [`Self::publish_own`] instead: if a peer has overwritten or tombstoned the record since `bytes` were
    /// read, `own` registers nothing and returns `false`, so [`republish_own`] never restores it; `publish_own` writes
    /// and registers as one step. At start-up a `false` only means the store changed between the scan's read and the
    /// lock, which the compare exists to catch; its callers drop it, so the function is not `#[must_use]`.
    pub(crate) fn own(&self, ctx: &CoreCtx, path: String, bytes: Vec<u8>) -> bool {
        let _order = self.own_lock.lock().unwrap_or_else(std::sync::PoisonError::into_inner);
        if mycelium_core::ops::kv_get(ctx, &path).as_deref() != Some(bytes.as_slice()) {
            return false;
        }
        self.own_records.pin().insert(path, bytes);
        true
    }

    /// Publish one of this node's own records: write `bytes` at `path` unless the store holds them already, and register
    /// them for republishing — **as one step** against [`republish_own`], which otherwise could find the store's new
    /// bytes different from the old registration at the same path and write the old record back over the fleet (the
    /// change of roots' certificate record, 2026-12-16).
    pub(crate) fn publish_own(&self, ctx: &CoreCtx, path: String, bytes: Vec<u8>) {
        self.publish_own_unless(ctx, &path, bytes, |_| false);
    }

    /// [`Self::publish_own`], or, when the store holds a record at `path` that `stands`, that one: compared and written as
    /// one step, so of two writers the second keeps what the first wrote.
    fn publish_own_unless(&self, ctx: &CoreCtx, path: &str, bytes: Vec<u8>, stands: impl FnOnce(&[u8]) -> bool) {
        let _order = self.own_lock.lock().unwrap_or_else(std::sync::PoisonError::into_inner);
        let (path, held) = (path.to_string(), mycelium_core::ops::kv_get(ctx, path));
        let bytes = match held {
            Some(held) if stands(&held) => held.to_vec(),
            _ => bytes,
        };
        if mycelium_core::ops::kv_get(ctx, &path).as_deref() != Some(bytes.as_slice()) {
            let _ = mycelium_core::ops::kv_set_over(ctx, Arc::from(path.as_str()), bytes::Bytes::from(bytes.clone()));
        }
        self.own_records.pin().insert(path, bytes);
    }
}

// ── The fold ───────────────────────────────────────────────────────────────────────────────────

fn skew_ms(ctx: &CoreCtx) -> u64 {
    match ctx.config.max_clock_drift_ms {
        0 => DEFAULT_SKEW_MS,
        d => d,
    }
}

/// Is this certificate record dated past what a peer allows, by this node's clock and its own bound?
fn dated_ahead(ctx: &CoreCtx, record: &[u8]) -> bool {
    NodeRecord::parse(record).is_ok_and(|r| r.first_issued_ms.max(r.identity.issued_ms.unwrap_or(0)) > mycelium_core::sim_seam::wall_now_ms().saturating_add(skew_ms(ctx)))
}

/// What the CA check and the parse say about one certificate, cached by the DER's hash: `None` when
/// the CA did not issue it, it is not valid now, or it carries no Ed25519 key.
#[derive(Clone)]
struct CertFacts {
    key: [u8; 32],
    /// When the key was first certified: its rank.
    first: u64,
}

/// The roots generation, how long the certificate's dates let it stand, the verdict, and what was found of the endorsement where the check reached it.
type CachedCert = (u64, CertSpan, Option<CertFacts>, Option<EndorsementVerdict>);

/// The CA check and the parse of `der`, once per distinct certificate (the final review's finding
/// 3: a record can carry the same certificate thousands of times). The cache is bounded: past
/// [`CERT_CACHE_MAX`] entries it is cleared, never grown.
///
/// **Re-judged when the roots change** (identity-and-lifecycle I2, R4): each verdict carries the roots
/// generation [`NodeTls::verify_member_cert_tagged`](mycelium_core::tls::NodeTls::verify_member_cert_tagged)
/// read before it loaded the chain check, and a verdict whose generation is not the node's current one is
/// a miss. Clearing the cache when the roots change would not do: a fold judging across `activate` would
/// insert its old-roots verdict after the clear.
///
/// `pass`: the pass over the node's records this is part of. What it knows of the endorsement is not checked again.
fn cert_facts(ledger: &IdentityLedger, tls: &mycelium_core::tls::NodeTls, der: &[u8], pass: Option<&Pass<'_, EndorsementVerdict>>) -> (u64, Option<CertFacts>) {
    cert_facts_with(ledger, tls, der, pass, || {})
}

/// [`cert_facts`], running `between` after the judgment and before its verdict is cached — the plant
/// the roots-generation test (I2, exit 18) changes the roots in.
/// Empty the certificate cache — what clearing it at a change of roots would do (I2's roots-generation tests).
#[cfg(test)]
pub(super) fn clear_cert_cache_for_test(ledger: &IdentityLedger) {
    ledger.cert_cache.pin().clear();
}

/// How many certificates `node`'s anchor for `key` keeps, and their issuer names (I2, R4's tests).
#[cfg(test)]
pub(super) fn kept_for_test(ledger: &IdentityLedger, node: &NodeId, key: &[u8; 32]) -> Vec<Vec<u8>> {
    ledger.anchors_seen.pin().get(node).and_then(|m| m.get(key).map(|a| a.certs.iter().map(|c| c.issuer.clone()).collect())).unwrap_or_default()
}

/// Whether this node holds an entry for `node`'s kept anchors at all (I2, must-address 7's tests).
#[cfg(test)]
pub(super) fn has_anchor_entry_for_test(ledger: &IdentityLedger, node: &NodeId) -> bool {
    ledger.anchors_seen.pin().contains_key(node)
}

/// One node's fold under the generation it reads now; whether it completed (I2, #768's M3 test).
#[cfg(test)]
pub(super) fn fold_node_for_test(ctx: &TaskCtx, node: &NodeId) -> bool {
    let Some(tls) = ctx.tls.get() else { return false };
    fold_node(ctx, tls, node, tls.roots_generation(), &NodeRows::of(ctx, node), &Ahead::default()).is_some()
}

/// Whether [`cert_facts_with`] gives `der` facts (I2's roots-generation tests).
#[cfg(test)]
pub(super) fn cert_verdict_for_test(ledger: &IdentityLedger, tls: &mycelium_core::tls::NodeTls, der: &[u8], between: impl FnOnce()) -> bool {
    cert_facts_with(ledger, tls, der, None, between).1.is_some()
}

/// The verdict and the roots generation it was reached under (the cached one's tag on a hit).
fn cert_facts_with(
    ledger: &IdentityLedger, tls: &mycelium_core::tls::NodeTls, der: &[u8], pass: Option<&Pass<'_, EndorsementVerdict>>, between: impl FnOnce(),
) -> (u64, Option<CertFacts>) {
    #[cfg(test)]
    ledger.certs_asked.fetch_add(1, Ordering::Relaxed);
    let digest: [u8; 32] = sha256(der);
    // Asked before the cache is, so that the pass has looked at every record it meets.
    let known = pass.and_then(|p| p.look(&digest));
    let learn = |found: Option<EndorsementVerdict>| {
        if let (Some(pass), Some(found)) = (pass, found.filter(|f| known != Some(*f))) {
            pass.learn(digest, found);
        }
    };
    let now = mycelium_core::sim_seam::wall_now_ms();
    if let Some((generation, span, hit, found)) = ledger.cert_cache.pin().get(&digest)
        && *generation == tls.roots_generation()
        && span.holds(now)
    {
        learn(*found);
        return (*generation, hit.clone());
    }
    let (generation, facts, found) = match NodeRecord::parse(der) {
        Ok(record) => {
            let (generation, verdict, found) = tls.verify_node_record_knowing(&record, known, now);
            #[cfg(test)]
            if found.is_some() && found != known {
                ledger.endorsements_checked.fetch_add(1, Ordering::Relaxed);
            }
            learn(found);
            if let Err(why) = verdict {
                ledger.refuse_record(&digest, why);
            }
            (generation, verdict.is_ok().then_some(CertFacts { key: record.identity.key, first: record.first_issued_ms }), found)
        }
        Err(why) => {
            ledger.refuse_record(&digest, why);
            (tls.roots_generation(), None, None)
        }
    };
    between();
    let cache = ledger.cert_cache.pin();
    if cache.len() >= CERT_CACHE_MAX {
        cache.clear();
    }
    // A record's certificate comes first in it, and the walk reads no further.
    cache.insert(digest, (generation, CertSpan::of(der, now), facts.clone(), found));
    (generation, facts)
}

/// Judge one certificate record for `node`: issued **and endorsed** by the fleet CA and valid now, naming `node` by URI,
/// for `expect` when a path names the key, issued no later than the wall clock plus the skew bound.
/// `Some((key, first_issued_ms))` for a record that anchors.
fn judge_cert(ctx: &CoreCtx, tls: &mycelium_core::tls::NodeTls, ledger: &IdentityLedger, node: &NodeId, der: &[u8], expect: Option<[u8; 32]>) -> Option<([u8; 32], u64)> {
    judge_cert_tagged(ctx, tls, ledger, node, der, expect, None).1
}

/// [`judge_cert`], with the roots generation the chain verdict was reached under (identity-and-lifecycle I2, R4): a
/// fold merges a verdict into the kept anchors only when it was reached under the generation the fold started at.
fn judge_cert_tagged(
    ctx: &CoreCtx, tls: &mycelium_core::tls::NodeTls, ledger: &IdentityLedger, node: &NodeId, der: &[u8], expect: Option<[u8; 32]>,
    pass: Option<&Pass<'_, EndorsementVerdict>>,
) -> (u64, Option<([u8; 32], u64)>) {
    // The parse is free; refuse on it before the CA check.
    let id = match NodeRecord::parse(der) {
        Ok(record) => record.identity,
        Err(why) => {
            ledger.refuse_record(&sha256(der), why);
            return (tls.roots_generation(), None);
        }
    };
    if expect.is_some_and(|k| k != id.key) || !id.node_uris.contains(&mycelium_core::tls::node_uri(node)) {
        return (tls.roots_generation(), None);
    }
    let issued = id.issued_ms.unwrap_or(0);
    if issued > mycelium_core::sim_seam::wall_now_ms().saturating_add(skew_ms(ctx)) {
        ledger.cert_future.fetch_add(1, Ordering::Relaxed);
        tracing::warn!(%node, issued_ms = issued, "certificate record issued in the future beyond the skew bound: ignored (identity_cert_future)");
        return (tls.roots_generation(), None);
    }
    let (generation, facts) = cert_facts(ledger, tls, der, pass);
    (generation, facts.map(|f| (f.key, f.first)))
}

/// A record `judge_cert_tagged` passed under the roots generation `judged`, as an [`Offered`] kept certificate.
fn offered(record: &[u8], judged: u64) -> Option<Offered> {
    kept(record, judged).map(|(key, cert)| Offered { key, cert })
}

/// A certificate record as an anchor keeps it, and the key it is of.
fn kept(record: &[u8], judged: u64) -> Option<([u8; 32], KeptCert)> {
    let r = NodeRecord::parse(record).ok()?;
    let issuer = mycelium_core::tls::cert_issuer_der(r.cert)?;
    let expires = mycelium_core::tls::cert_not_after_ms(r.cert).unwrap_or(u64::MAX);
    let issued = (r.first_issued_ms, r.identity.issued_ms.unwrap_or(0));
    Some((r.identity.key, KeptCert { der: Arc::from(record), digest: sha256(record), issuer, issued, judged, expires }))
}

/// A revocation record found for a node: where, its bytes, and what it says.
struct Candidate {
    path: String,
    bytes: Vec<u8>,
    signed: SignedRevocation,
}

impl Candidate {
    fn revoked(&self) -> [u8; 32] {
        self.signed.revocation.revoked_key
    }

    fn end(&self) -> KeyEnd {
        let r = &self.signed.revocation;
        match r.kind {
            RevocationKind::Retired => KeyEnd::retired(r.cut_off),
            RevocationKind::Stolen => KeyEnd::stolen(r.cut_off),
        }
    }
}

/// Read the revocation record at `path` for `node`: its path agrees with its body, and its parts with each other. Who signed
/// it is not looked at yet.
fn candidate(node: &NodeId, path: &str, bytes: &[u8]) -> Option<Candidate> {
    let signed = SignedRevocation::decode(bytes).ok()?;
    (&signed.revocation.node_id == node && signed.path() == path).then(|| Candidate { path: path.to_string(), bytes: bytes.to_vec(), signed })
}

/// What the checks of one record said, apart from rank, which can also rest on what this node knows of the keys already.
#[derive(Clone, Copy)]
pub(super) struct Checked {
    /// When each key was first certified, where the certificate the record carries is one of this fleet's CA's.
    revoker_first: Option<u64>,
    revoked_first: Option<u64>,
}

/// What is known of a revocation, by the hash of its path and bytes.
#[derive(Clone, Copy)]
pub(super) struct Verdict {
    /// The roots generation its certificates were judged under.
    generation: u64,
    /// When to look again, ms: for a certificate dated ahead of the clock. `u64::MAX` for never.
    again_ms: u64,
    /// `None` for one that is no record or that the pair it names did not sign, which rests on its bytes alone.
    said: Option<Checked>,
}

impl Verdict {
    const NOT_SIGNED: Self = Self { generation: 0, again_ms: u64::MAX, said: None };

    fn holds(&self, generation: u64, now_ms: u64) -> bool {
        self.said.is_none() || self.generation == generation && now_ms < self.again_ms
    }
}

type Verdicts = HashMap<[u8; 32], Verdict>;

/// Check the signature of `c`, unless it is `known_signed`, and both certificates, whose endorsements `endorsed` remembers. **Each
/// certificate is judged as of its own issue**, so a revocation counts for as long as anybody could use the key it ends, and not only until
/// the certificate of the key that signed it ends.
///
/// A certificate dated ahead of this node's clock is not judged yet: the verdict says when to look again.
fn check_record(ctx: &TaskCtx, tls: &mycelium_core::tls::NodeTls, c: &Candidate, known_signed: bool, endorsed: &Pass<'_, EndorsementVerdict>) -> Verdict {
    if !known_signed {
        #[cfg(test)]
        ctx.identity_ledger.revocations_checked.fetch_add(1, Ordering::Relaxed);
        if !c.signed.verify_signature(tls.fleet()) {
            return Verdict::NOT_SIGNED;
        }
    }
    let latest = mycelium_core::sim_seam::wall_now_ms().saturating_add(skew_ms(ctx));
    let (mut generation, mut again_ms) = (tls.roots_generation(), u64::MAX);
    let mut first = |record: &[u8]| -> Option<u64> {
        let read = NodeRecord::parse(record).ok()?;
        // Dated ahead of this node's clock: not now, and looked at again later.
        let issued = read.identity.issued_ms.unwrap_or(u64::MAX);
        if issued > latest {
            again_ms = again_ms.min(issued.saturating_sub(skew_ms(ctx)));
            return None;
        }
        let digest = sha256(record);
        let known = endorsed.look(&digest);
        let (judged, verdict, found) = tls.verify_node_record_knowing(&read, known, issued);
        if let Some(found) = found.filter(|f| known != Some(*f)) {
            #[cfg(test)]
            ctx.identity_ledger.endorsements_checked.fetch_add(1, Ordering::Relaxed);
            endorsed.learn(digest, found);
        }
        generation = generation.min(judged);
        verdict.is_ok().then_some(read.first_issued_ms)
    };
    let (revoker_first, revoked_first) = (first(&c.signed.revoker_record), first(&c.signed.revoked_record));
    Verdict { generation, again_ms, said: Some(Checked { revoker_first, revoked_first }) }
}

/// **Whether the revocation at `path` proves itself**, and whose it is ([`mycelium_core::tls::RevocationProof`]): every check a fold makes of a record
/// before it counts it, from the record alone. What the CA has said of the key that signs is not looked at: the fold that follows does. What is found
/// genuine is remembered for that fold, which then does not set it behind whatever others have written there.
pub(crate) fn proves_itself(ctx: &TaskCtx, path: &str, bytes: &[u8], may_check: &mut dyn FnMut() -> bool) -> Option<NodeId> {
    let node: NodeId = path.strip_prefix(REVOCATION_PREFIX)?.split('/').next()?.parse().ok()?;
    let tls = ctx.tls.get()?;
    if ctx.removed.is_node_removed(&node) {
        return None;
    }
    let c = candidate(&node, path, bytes)?;
    let ledger = &ctx.identity_ledger;
    let digest = sha256(&[path.as_bytes(), &[0], bytes].concat());
    let known = ledger.judged_records.known(&node, &digest).filter(|v| v.holds(tls.roots_generation(), mycelium_core::sim_seam::wall_now_ms()));
    let verdict = match known {
        Some(v) => v,
        None if may_check() => check_record(ctx, tls, &c, false, &ledger.endorsed.pass(&node)),
        None => return None,
    };
    let Checked { revoker_first, revoked_first } = verdict.said?;
    if revoker_first? <= revoked_first? {
        return None;
    }
    if known.is_none() {
        ledger.judged_records.pass(&node).learn(digest, verdict);
    }
    Some(node)
}

/// One node's fold: its anchored keys (with first issuance) and the revocations that count.
struct Folded {
    anchors: HashMap<[u8; 32], u64>,
    ca: super::ca_ended::Ends,
    counted: Vec<Candidate>,
}

/// A counted revocation this node remembers.
#[derive(Clone)]
struct Counted {
    path: String,
    bytes: Arc<[u8]>,
    revoked: [u8; 32],
    /// The key that signed it, and when that was first certified.
    by: ([u8; 32], u64),
    end: KeyEnd,
    /// When the key that ended was first certified.
    first: u64,
    /// Whether the journal holds it.
    durable: Arc<AtomicBool>,
}

impl Counted {
    fn of(c: &Candidate, durable: bool) -> Self {
        Self {
            path: c.path.clone(),
            bytes: Arc::from(c.bytes.as_slice()),
            revoked: c.revoked(),
            by: (c.signed.revoker(), NodeRecord::parse(&c.signed.revoker_record).map_or(u64::MAX, |r| r.first_issued_ms)),
            end: c.end(),
            first: NodeRecord::parse(&c.signed.revoked_record).map_or(0, |r| r.first_issued_ms),
            durable: Arc::new(AtomicBool::new(durable)),
        }
    }
}

/// What [`EndedKeys::add`] did with a record.
#[derive(PartialEq, Eq)]
enum Added {
    New,
    /// It says nothing not known already.
    Nothing,
    /// The node already has [`JOURNAL_PER_NODE`] stolen keys, or the journal is full.
    Full,
}

/// Which keys each node has ended, and the records it is known from: for a key, of each key that ended it, at most two, the one with
/// the earliest cut-off and the one with the earliest that calls it stolen. A record is replaced only by one of the same signer that
/// says as much, **so a thief's does not stand in for an honest one** that would be missed when the CA ends the thief's key. Of
/// more than [`REVOKERS_KEPT`] signers those needed to say all of it stay, and then those certified first.
///
/// **After records fell with a signer the CA ended ([`EndedKeys::uphold`]), the cut-off here can be later than the earliest one that
/// still stands**, if its record had left to make room. That the key ended is right all the same. Whoever applies a cut-off to stored
/// values has to allow for it: the store's records say it whole.
#[derive(Default)]
pub(crate) struct EndedKeys {
    by_node: papaya::HashMap<NodeId, Vec<Counted>>,
    total: AtomicUsize,
    /// Records in the journal that are no longer among these.
    superseded: AtomicUsize,
}

impl EndedKeys {
    fn of(&self, node: &NodeId) -> HashMap<[u8; 32], KeyEnd> {
        let mut out: HashMap<[u8; 32], KeyEnd> = HashMap::new();
        for c in self.by_node.pin().get(node).into_iter().flatten() {
            out.entry(c.revoked).and_modify(|e| *e = e.and(c.end)).or_insert(c.end);
        }
        out
    }

    fn records(&self, node: &NodeId) -> Vec<Counted> {
        self.by_node.pin().get(node).cloned().unwrap_or_default()
    }

    fn add(&self, node: &NodeId, new: Counted) -> Added {
        let mut done = (Added::Nothing, 0usize, 0usize);
        let room = self.total.load(Ordering::Relaxed) < JOURNAL_TOTAL;
        self.by_node.pin().compute(node.clone(), |existing| {
            let held = existing.map(|(_, v)| v.as_slice()).unwrap_or_default();
            let (same, mut next): (Vec<&Counted>, Vec<&Counted>) = held.iter().partition(|c| c.revoked == new.revoked);
            let all = |records: &[&Counted]| records.iter().map(|c| c.end).reduce(KeyEnd::and);
            let (mut mine, mut others): (Vec<&Counted>, Vec<&Counted>) = same.iter().copied().partition(|c| c.by.0 == new.by.0);
            let before = all(&mine);
            let after = before.map_or(new.end, |b| b.and(new.end));
            if before == Some(after) {
                done = (Added::Nothing, 0, 0);
                return papaya::Operation::Abort(());
            }
            // Without room only what changes the answer for a key already here is taken.
            let told = all(&others);
            if before.is_none() && !room && told.is_none_or(|t| t.and(new.end) == t) {
                done = (if told.is_none() { Added::Full } else { Added::Nothing }, 0, 0);
                return papaya::Operation::Abort(());
            }
            // The fewest that still say all this signer said: the new one, and one held record where it does not say it alone.
            mine.retain(|c| new.end != after && c.end.and(new.end) == after);
            mine.truncate(1);
            mine.push(&new);
            others.extend(mine);
            let said = all(&others);
            loop {
                let mut signers: Vec<([u8; 32], u64)> = others.iter().map(|c| c.by).collect();
                signers.sort_by_key(|(key, first)| (*first, *key));
                signers.dedup();
                let spare = |by: &[u8; 32]| all(&others.iter().copied().filter(|c| c.by.0 != *by).collect::<Vec<_>>()) == said;
                match signers.iter().rev().map(|(by, _)| *by).find(spare) {
                    Some(by) if signers.len() > REVOKERS_KEPT => others.retain(|c| c.by.0 != by),
                    _ => break,
                }
            }
            if !others.iter().any(|c| std::ptr::eq(*c, &new)) {
                done = (Added::Nothing, 0, 0);
                return papaya::Operation::Abort(());
            }
            next.extend(others);
            let keys: HashSet<[u8; 32]> = next.iter().map(|c| c.revoked).collect();
            if keys.len() > JOURNAL_PER_NODE {
                let stolen: HashSet<[u8; 32]> = next.iter().filter(|c| c.end.stolen.is_some()).map(|c| c.revoked).collect();
                let Some(oldest) = next.iter().filter(|c| !stolen.contains(&c.revoked)).min_by_key(|c| (c.first, c.revoked)).map(|c| c.revoked) else {
                    done = (Added::Full, 0, 0);
                    return papaya::Operation::Abort(());
                };
                next.retain(|c| c.revoked != oldest);
                if oldest == new.revoked {
                    done = (Added::Nothing, 0, 0);
                    return papaya::Operation::Abort(());
                }
            }
            let next: Vec<Counted> = next.into_iter().cloned().collect();
            done = (Added::New, held.len(), next.len());
            papaya::Operation::Insert(next)
        });
        let (added, before, after) = done;
        if added == Added::New {
            self.total.fetch_add(after, Ordering::Relaxed);
            self.total.fetch_sub(before, Ordering::Relaxed);
            self.superseded.fetch_add((before + 1).saturating_sub(after), Ordering::Relaxed);
        }
        added
    }

    /// Forget the records of `node` that do not stand once the CA has ended the key that signed them. `first`: when a key was
    /// first certified, as this node knows it.
    pub(super) fn uphold(&self, node: &NodeId, ca: &super::ca_ended::Ends, first: &HashMap<[u8; 32], u64>) {
        if ca.all().is_empty() {
            return;
        }
        let mut gone = 0;
        self.by_node.pin().compute(node.clone(), |existing| {
            let held = existing.map(|(_, v)| v.as_slice()).unwrap_or_default();
            let next: Vec<Counted> = held.iter().filter(|c| ca.upholds(&c.by.0, first.get(&c.by.0).copied().unwrap_or(c.by.1))).cloned().collect();
            gone = held.len() - next.len();
            if gone == 0 { papaya::Operation::Abort(()) } else { papaya::Operation::Insert(next) }
        });
        self.total.fetch_sub(gone, Ordering::Relaxed);
        self.superseded.fetch_add(gone, Ordering::Relaxed);
    }

    #[cfg(test)]
    pub(super) fn add_for_test(&self, node: &NodeId, r: &SignedRevocation) -> bool {
        self.add(node, Counted::of(&candidate(node, &r.path(), &r.encode()).unwrap(), false)) == Added::New
    }

    #[cfg(test)]
    pub(super) fn signers_for_test(&self, node: &NodeId) -> usize {
        self.records(node).iter().map(|c| c.by.0).collect::<HashSet<_>>().len()
    }

    #[cfg(test)]
    pub(super) fn keys_for_test(&self, node: &NodeId) -> HashSet<[u8; 32]> {
        self.of(node).into_keys().collect()
    }

    #[cfg(test)]
    pub(super) fn keeps_for_test(&self, node: &NodeId, r: &SignedRevocation) -> bool {
        self.keeps(node.as_str(), &r.path(), &r.encode())
    }

    #[cfg(test)]
    pub(super) fn on_disk_for_test(&self, node: &NodeId) {
        self.records(node).iter().for_each(|c| c.durable.store(true, Ordering::Release));
    }

    /// Whether a rewrite of the journal keeps this record: one of these, or one whose successors are not all on disk yet.
    fn keeps(&self, node: &str, path: &str, bytes: &[u8]) -> bool {
        let (Ok(node), Ok(signed)) = (node.parse::<NodeId>(), SignedRevocation::decode(bytes)) else { return true };
        let by_node = self.by_node.pin();
        let mut of_key = by_node.get(&node).into_iter().flatten().filter(|c| c.revoked == signed.revocation.revoked_key).peekable();
        if of_key.peek().is_some() && of_key.any(|c| (c.path == path && *c.bytes == *bytes) || !c.durable.load(Ordering::Acquire)) {
            return true;
        }
        let _ = self.superseded.fetch_update(Ordering::Relaxed, Ordering::Relaxed, |n| n.checked_sub(1));
        false
    }
}

/// Re-judge, under the roots generation `g0`, every certificate `node`'s anchors keep that was judged under another
/// (identity-and-lifecycle I2, R4): `digest → verdict`, only for verdicts reached under `g0` itself — one reached under
/// a later generation is left out, and the next fold judges it.
fn rejudge_kept(
    ctx: &CoreCtx, tls: &mycelium_core::tls::NodeTls, ledger: &IdentityLedger, node: &NodeId, g0: u64, pass: &Pass<'_, EndorsementVerdict>,
) -> HashMap<[u8; 32], bool> {
    let now = mycelium_core::sim_seam::wall_now_ms();
    let stale: Vec<([u8; 32], Arc<[u8]>)> = ledger.anchors_seen.pin().get(node).map(|m| {
        m.iter().flat_map(|(k, a)| a.certs.iter().filter(|c| c.judged != g0 || now >= c.expires).map(move |c| (*k, Arc::clone(&c.der)))).collect()
    }).unwrap_or_default();
    let mut out = HashMap::new();
    for (key, der) in stale {
        let (tag, verdict) = judge_cert_tagged(ctx, tls, ledger, node, &der, Some(key), Some(pass));
        if tag == g0 {
            out.insert(sha256(&der), verdict.is_some());
        }
    }
    out
}

/// Merge `offered` into `node`'s kept anchors, and apply `rejudged` to the certificates they keep (identity-and-lifecycle
/// I2, R4). Each key's rank is its kept certificates' **lowest** issuance — a later re-issue of a key never raises it
/// (the final review's finding 2). A kept certificate `rejudged` refuses is dropped, a key with none left is dropped,
/// and the node's entry stays when it is empty (fails closed). Only verdicts reached under `g0` are merged, and when the
/// roots generation has moved from `g0` **nothing** is merged: `None`, and the caller folds again. Retry-safe `compute`
/// (the closure is a pure function of what it reads and its inputs), so two folds never drop each other's anchors
/// (finding 5). Newly kept certificates are journaled after the merge (memory, then the journal).
fn merge_anchors_seen(
    ledger: &IdentityLedger,
    tls: &mycelium_core::tls::NodeTls,
    node: &NodeId,
    offered: &[Offered],
    rejudged: &HashMap<[u8; 32], bool>,
    g0: u64,
) -> Option<HashMap<[u8; 32], u64>> {
    let mut merged_out: Option<HashMap<[u8; 32], u64>> = None;
    let mut fresh: Vec<([u8; 32], Arc<[u8]>)> = Vec::new();
    let mut gone: Vec<[u8; 32]> = Vec::new();
    let mut dropped = 0u64;
    let mut capped = 0u64;
    ledger.anchors_seen.pin().compute(node.clone(), |existing| {
        fresh.clear();
        gone.clear();
        dropped = 0;
        capped = 0;
        merged_out = None;
        #[cfg(test)]
        if let Some(plant) = MERGE_PLANT.with(|p| p.borrow_mut().take()) {
            plant();
        }
        if tls.roots_generation() != g0 {
            return papaya::Operation::Abort(());
        }
        let mut m: HashMap<[u8; 32], KeptAnchor> = existing.map(|(_, m)| m.clone()).unwrap_or_default();
        for a in m.values_mut() {
            a.certs.retain_mut(|c| {
                let digest = c.digest;
                match rejudged.get(&digest) {
                    Some(true) => {
                        c.judged = g0;
                        true
                    }
                    Some(false) => {
                        dropped += 1;
                        false
                    }
                    None => true,
                }
            });
        }
        m.retain(|_, a| !a.certs.is_empty());
        for o in offered {
            if o.cert.judged == g0 {
                m.entry(o.key).or_default().keep(o.cert.clone());
            }
        }
        if m.len() > MAX_CERTS_PER_NODE {
            let mut v: Vec<([u8; 32], u64)> = m.iter().map(|(k, a)| (*k, a.rank().unwrap_or(0))).collect();
            v.sort_by(|a, b| b.1.cmp(&a.1).then(a.0.cmp(&b.0)));
            for (k, _) in v.into_iter().skip(MAX_CERTS_PER_NODE) {
                m.remove(&k);
                capped += 1;
            }
        }
        // Every kept certificate is offered to the journal, which skips what is journaled or in flight: a failed or
        // never-handed append is tried again here (#805's review F2).
        fresh = m.values().flat_map(|a| a.certs.iter()).map(|c| (c.digest, Arc::clone(&c.der))).collect();
        // Certificates this merge stops keeping (dropped, replaced or capped): their retry bookkeeping goes with them.
        gone = existing.map(|(_, old)| {
            old.values().flat_map(|a| a.certs.iter()).filter(|c| !fresh.iter().any(|(d, _)| *d == c.digest)).map(|c| c.digest).collect()
        }).unwrap_or_default();
        merged_out = Some(m.iter().filter_map(|(k, a)| a.rank().map(|r| (*k, r))).collect());
        if existing.is_none() && m.is_empty() {
            return papaya::Operation::Abort(());
        }
        if existing.is_some_and(|(_, old)| *old == m) {
            papaya::Operation::Abort(())
        } else {
            papaya::Operation::Insert(m)
        }
    });
    if dropped > 0 {
        ledger.anchors_dropped.fetch_add(dropped, Ordering::Relaxed);
        tracing::warn!(%node, certificates = dropped, "kept anchor certificates no longer verify against this node's roots: dropped");
    }
    if capped > 0 {
        ledger.over_cap.fetch_add(capped, Ordering::Relaxed);
    }
    for (digest, der) in &fresh {
        ledger.journal_record(node, der, *digest);
    }
    ledger.prune_anchor_bookkeeping(node, &gone);
    merged_out
}

#[cfg(test)]
thread_local! {
    /// A plant for exit 18's merge race (#768's M3): run inside the next `merge_anchors_seen` closure on this thread,
    /// before its generation check — where a test changes the roots between a fold's judging and its merge.
    pub(super) static MERGE_PLANT: std::cell::RefCell<Option<Box<dyn FnOnce()>>> = const { std::cell::RefCell::new(None) };
}

/// One node's fold under the roots generation `g0` the whole fold started at; `None` when the roots changed during it
/// (nothing was merged — the caller folds again).
fn fold_node(ctx: &TaskCtx, tls: &mycelium_core::tls::NodeTls, node: &NodeId, g0: u64, rows: &NodeRows, ahead: &Ahead) -> Option<Folded> {
    let ledger = &ctx.identity_ledger;
    // Stratum 0 (I2, R4) — the certificates the anchors keep, re-judged when the roots changed since they were judged.
    let pass = ledger.endorsed.pass(node);
    let rejudged = rejudge_kept(ctx, tls, ledger, node, g0, &pass);
    // Stratum 1a — the store's certificate records: parse first, CA-check what survives.
    let mut offers: Vec<Offered> = Vec::new();
    for (path, der) in &rows.certificates {
        let Some(expect) = path.rsplit('/').next().and_then(parse_hex32) else { continue };
        if let (tag, Some(_)) = judge_cert_tagged(ctx, tls, ledger, node, der, Some(expect), Some(&pass))
            && let Some(o) = offered(der, tag)
        {
            offers.push(o);
        }
    }
    let known_anchors = merge_anchors_seen(ledger, tls, node, &offers, &rejudged, g0)?;
    // The CA's word comes first: it decides which of the node's own revocations stand.
    let ca = super::ca_ended::take_up(ctx, tls, node, &rows.by_ca, &ahead.by_ca);
    let known: Vec<(Candidate, Checked)> = checked_records(ctx, tls, node, &rows.revocations, &known_anchors, &ahead.own, &pass);
    // The certificates they carry stand for their keys as the store's records do: hiding a node's certificate records does not
    // hide the key that signed.
    let mut carried: Vec<Offered> = Vec::new();
    for der in known.iter().flat_map(|(c, _)| [&c.signed.revoker_record, &c.signed.revoked_record]) {
        if let (tag, Some(_)) = judge_cert_tagged(ctx, tls, ledger, node, der, None, Some(&pass))
            && let Some(o) = offered(der, tag)
        {
            carried.push(o);
        }
    }
    let mut anchors = merge_anchors_seen(ledger, tls, node, &carried, &HashMap::new(), g0)?;
    pass.finish();
    if anchors.len() > MAX_CERTS_PER_NODE {
        let mut v: Vec<([u8; 32], u64)> = anchors.into_iter().collect();
        v.sort_by(|a, b| b.1.cmp(&a.1).then(a.0.cmp(&b.0)));
        ledger.over_cap.fetch_add((v.len() - MAX_CERTS_PER_NODE) as u64, Ordering::Relaxed);
        v.truncate(MAX_CERTS_PER_NODE);
        anchors = v.into_iter().collect();
    }
    // Rank. The record shows it by the two certificates it carries. Where one of them is not this CA's, or this node knows an
    // earlier first issue of the key, the certificate this node keeps for the same key stands in. The key that signs may have
    // been revoked itself: what it revoked before holds, since authority flows only to the past.
    let first = |key: [u8; 32], shown: Option<u64>| [shown, anchors.get(&key).copied()].into_iter().flatten().min();
    ledger.ended.uphold(node, &ca, &anchors);
    let same_pair = |record: &[u8], key: [u8; 32]| {
        let of = |r: &[u8]| NodeRecord::parse(r).ok().and_then(|r| r.pair());
        let pair = of(record);
        pair.is_some() && ledger.anchors_seen.pin().get(node).and_then(|m| m.get(&key)).is_some_and(|a| a.certs.iter().any(|c| of(&c.der) == pair))
    };
    let counted = known.into_iter().filter(|(c, checked)| {
        let revoker = c.signed.revoker();
        let genuine = checked.revoker_first.is_some() || same_pair(&c.signed.revoker_record, revoker);
        let ranks = (first(revoker, checked.revoker_first), first(c.revoked(), checked.revoked_first));
        genuine && matches!(ranks, (Some(by), Some(of)) if by > of && ca.upholds(&revoker, by))
    }).map(|(c, _)| c).collect();
    Some(Folded { anchors, ca, counted })
}

/// What a pass checked of one node's records before it took the judging lock.
#[derive(Default)]
struct Ahead {
    own: Verdicts,
    by_ca: super::ca_ended::Refused,
}

/// Where a large pile is known for `node`, check the next part of it ([`super::ca_ended::slice`]) while nobody waits: the fold under
/// the lock then finds the answers.
fn check_ahead(ctx: &TaskCtx, tls: &mycelium_core::tls::NodeTls, node: &NodeId, rows: &NodeRows) -> Ahead {
    let ledger = &ctx.identity_ledger;
    let own = match super::ca_ended::slice(rows.revocations.len()) {
        0 => HashMap::new(),
        most => {
            let anchors = ledger.anchors_seen.pin().get(node).map(|m| m.keys().map(|k| (*k, 0)).collect()).unwrap_or_default();
            look(ctx, tls, node, &rows.revocations, &anchors, (&ledger.judged_records.pass(node), &ledger.endorsed.pass(node)), (&HashMap::new(), most)).1
        }
    };
    Ahead { own, by_ca: super::ca_ended::check_ahead(ctx, tls, node, &rows.by_ca) }
}

/// The revocations of `node` that read and that the pair they name signed, with what their certificates show. `ahead`: what
/// [`check_ahead`] found. `endorsed`: the pass over the node's certificates this is part of.
fn checked_records(
    ctx: &TaskCtx, tls: &mycelium_core::tls::NodeTls, node: &NodeId, rows: &Rows, anchors: &HashMap<[u8; 32], u64>, ahead: &Verdicts, endorsed: &Pass<'_, EndorsementVerdict>,
) -> Vec<(Candidate, Checked)> {
    let ledger = &ctx.identity_ledger;
    let pass = ledger.judged_records.pass(node);
    let (out, learnt, waiting) = look(ctx, tls, node, rows, anchors, (&pass, endorsed), (ahead, FRESH_PER_FOLD));
    learnt.into_iter().for_each(|(digest, v)| pass.learn(digest, v));
    pass.finish();
    if waiting > 0 {
        ledger.over_cap.fetch_add(waiting as u64, Ordering::Relaxed);
        ledger.more.notify_one();
    }
    out
}

/// What [`look`] found: the genuine records, what is new to the memory, and how many are left.
type Looked = (Vec<(Candidate, Checked)>, Verdicts, usize);

/// Go through `rows`, the store's revocations of `node`, and then the ones this node remembers and the store no longer holds. At most `most` are
/// checked for the first time: half of them as drawn ([`turns`]), the others those that name a key among `anchors` first. One that is no record of this node, or lies at
/// another path than its own, is passed over and takes the place of none.
fn look(
    ctx: &TaskCtx, tls: &mycelium_core::tls::NodeTls, node: &NodeId, rows: &Rows, anchors: &HashMap<[u8; 32], u64>,
    (pass, endorsed): (&Pass<'_, Verdict>, &Pass<'_, EndorsementVerdict>), (ahead, most): (&Verdicts, usize),
) -> Looked {
    let ledger = &ctx.identity_ledger;
    let mut found: Vec<(String, Vec<u8>)> = rows
        .iter().filter(|(_, bytes)| bytes.len() <= MAX_REVOCATION).map(|(path, bytes)| (path.to_string(), bytes.to_vec())).collect();
    for c in ledger.ended.records(node) {
        if !found.iter().any(|(path, bytes)| *path == c.path && **bytes == *c.bytes) {
            found.push((c.path, c.bytes.to_vec()));
        }
    }
    let (generation, now) = (tls.roots_generation(), mycelium_core::sim_seam::wall_now_ms());
    let (mut learnt, mut out, mut fresh) = (Verdicts::new(), Vec::new(), Vec::new());
    for (path, bytes) in found {
        let digest = sha256(&[path.as_bytes(), &[0], &bytes].concat());
        let before = pass.look(&digest);
        let mut known = before.filter(|v| v.holds(generation, now));
        if let (None, Some(v)) = (known, ahead.get(&digest).filter(|v| v.holds(generation, now))) {
            learnt.insert(digest, *v);
            known = Some(*v);
        }
        // One that is no record is read once, too: its verdict is there to be found.
        let c = if known.is_some_and(|v| v.said.is_none()) { None } else { candidate(node, &path, &bytes) };
        match (known, c) {
            (Some(v), c) => out.extend(c.zip(v.said)),
            (None, None) => drop(learnt.insert(digest, Verdict::NOT_SIGNED)),
            // Its verdict no longer holds: the certificates are judged again, and what it signed is known.
            (None, Some(c)) => fresh.push((digest, c, before.is_some())),
        }
    }
    fresh.sort_by(|(_, a, _), (_, b, _)| a.path.cmp(&b.path));
    turns(&mut fresh, most);
    let waiting = fresh.len().saturating_sub(most);
    // Half the turns as drawn; the others for those that name an anchored key.
    let mut rest = fresh.split_off(fresh.len().min(most.div_ceil(2)));
    rest.sort_by_key(|(_, c, _)| !anchors.contains_key(&c.signed.revoker()));
    rest.truncate(most - fresh.len());
    for (digest, c, known_signed) in fresh.into_iter().chain(rest) {
        #[cfg(test)]
        ledger.certs_asked.fetch_add(2, Ordering::Relaxed);
        let v = check_record(ctx, tls, &c, known_signed, endorsed);
        learnt.insert(digest, v);
        out.extend(v.said.map(|checked| (c, checked)));
    }
    (out, learnt, waiting)
}

/// The store's records under `prefix`, in key order. **One walk over everything under `sys/`**, however few it gives.
pub(super) fn read(ctx: &TaskCtx, prefix: &str) -> Rows {
    #[cfg(test)]
    ctx.identity_ledger.store_walks.fetch_add(1, Ordering::Relaxed);
    crate::store::scan_kv_prefix(&ctx.kv_state, prefix)
}

pub(super) type Rows = Vec<(Arc<str>, bytes::Bytes)>;

/// What the store holds for one node, each kind in key order.
#[derive(Default)]
struct NodeRows {
    certificates: Rows,
    revocations: Rows,
    by_ca: Rows,
}

impl NodeRows {
    fn of(ctx: &TaskCtx, node: &NodeId) -> Self {
        let [certificates, revocations, by_ca] = [CERT_PREFIX, REVOCATION_PREFIX, CA_REVOCATION_PREFIX].map(|p| read(ctx, &format!("{p}{node}/")));
        Self { certificates, revocations, by_ca }
    }
}

/// What the store holds for every node, by the name in the path: three walks, however many names there are. Records under a name
/// that is no node's are left out, as nothing reads them.
fn rows_by_node(ctx: &TaskCtx) -> HashMap<NodeId, NodeRows> {
    let mut all: HashMap<NodeId, NodeRows> = HashMap::new();
    for prefix in [CERT_PREFIX, REVOCATION_PREFIX, CA_REVOCATION_PREFIX] {
        for (key, value) in read(ctx, prefix) {
            // A name written otherwise than the node writes it is another path, which a read for the node does not find either.
            if let Some((name, _)) = key[prefix.len()..].split_once('/')
                && let Some(node) = name.parse::<NodeId>().ok().filter(|n| n.as_str() == name)
            {
                let rows = all.entry(node).or_default();
                let of_kind = match prefix {
                    CERT_PREFIX => &mut rows.certificates,
                    REVOCATION_PREFIX => &mut rows.revocations,
                    _ => &mut rows.by_ca,
                };
                of_kind.push((key, value));
            }
        }
    }
    all
}

/// Every node named by a record in `rows`, a revocation this node remembers or an anchor it keeps.
fn nodes_with_records(ctx: &TaskCtx, rows: &HashMap<NodeId, NodeRows>) -> Vec<NodeId> {
    let mut nodes: HashSet<NodeId> = rows.keys().cloned().collect();
    for (n, _) in ctx.identity_ledger.ended.by_node.pin().iter() {
        nodes.insert(n.clone());
    }
    for (n, _) in ctx.identity_ledger.anchors_seen.pin().iter() {
        nodes.insert(n.clone());
    }
    nodes.extend(ctx.identity_ledger.ca_ended.nodes());
    let mut v: Vec<NodeId> = nodes.into_iter().collect();
    v.sort_by_key(|n| n.to_string());
    v
}

/// **Judge one node's records now**, on the calling thread: what a connection's reader asks for when it has applied a record
/// of a node it did not trust, before it reads on. A change of roots meanwhile judges it again; the fold that change asks
/// for judges it in any case.
pub(crate) fn judge_node(ctx: &TaskCtx, node: &NodeId) {
    #[cfg(test)]
    if let Some(plant) = ctx.identity_ledger.fold_plant.load_full() {
        plant();
    }
    let Some(tls) = ctx.tls.get() else { return };
    for _ in 0..3 {
        if judge_under(ctx, tls, node, tls.roots_generation(), None) {
            ctx.swim_health.certified(node);
            return;
        }
    }
}

/// One node's fold under the roots generation `g0`, and its standing published; `false` when the roots changed. **One judging
/// of a node at a time** ([`IdentityLedger::judging`]): a fleet-wide fold that read the store before a connection applied a
/// record would otherwise publish over what that connection judged after it.
///
/// `rows`: what the store held for the node when a fleet-wide fold read it, with what was checked of it since; `None` reads it now.
/// Rows older than what a connection judged meanwhile take nothing back: that is in the anchors and the revocations this node keeps,
/// which are read here, under the lock.
fn judge_under(ctx: &TaskCtx, tls: &mycelium_core::tls::NodeTls, node: &NodeId, g0: u64, rows: Option<(NodeRows, Ahead)>) -> bool {
    let ledger = &ctx.identity_ledger;
    let _one = ledger.judging.lock().unwrap_or_else(std::sync::PoisonError::into_inner);
    let (rows, ahead) = rows.unwrap_or_else(|| (NodeRows::of(ctx, node), Ahead::default()));
    let Some(folded) = fold_node(ctx, tls, node, g0, &rows, &ahead) else { return false };
    for c in &folded.counted {
        if ledger.record_counted(node, c) {
            let r = &c.signed.revocation;
            let key = hex32(&r.revoked_key);
            match r.kind {
                RevocationKind::Retired => tracing::info!(%node, %key, "identity key retired by its node: it no longer verifies for live use"),
                RevocationKind::Stolen => tracing::warn!(%node, %key, since_ms = mycelium_core::hlc::physical_ms(r.cut_off), "identity key called stolen by its node: it no longer verifies"),
            }
        }
    }
    // What this node counted before stays counted; a record it has no room to remember counts while it is in the store.
    let mut ended = ledger.ended.of(node);
    for c in &folded.counted {
        ended.entry(c.revoked()).and_modify(|e| *e = e.and(c.end())).or_insert(c.end());
    }
    for (key, end) in folded.ca.all() {
        ended.entry(*key).and_modify(|e| *e = e.and(*end)).or_insert(*end);
    }
    // A node whose kept anchors were all dropped keeps its (empty) entry, and has no trusted key: removing anchors
    // never takes a node back to legacy (#796's review, must-address 7). Only a node never anchored here is legacy.
    let anchored = if folded.anchors.is_empty() {
        ledger.anchors_seen.pin().contains_key(node).then(HashSet::new)
    } else if ledger.saturated.pin().contains(node) {
        // Fail closed: the newest anchored key alone, of those the CA has not ended.
        folded.anchors.iter().filter(|(k, _)| !folded.ca.all().contains_key(*k)).max_by(|a, b| a.1.cmp(b.1).then(b.0.cmp(a.0))).map(|(k, _)| [*k].into_iter().collect::<HashSet<_>>()).or_else(|| Some(HashSet::new()))
    } else {
        Some(folded.anchors.keys().copied().collect::<HashSet<_>>())
    };
    let standing = NodeStanding { anchored, ended };
    if tls.roots_generation() != g0 {
        return false;
    }
    if ctx.key_standing.get(node).as_deref() != Some(&standing) {
        ctx.key_standing.set(node, standing);
    }
    true
}

/// Recompute every node's standing from the store, the carried certificates and the journal, and
/// publish it to `CoreCtx::key_standing`; journal newly counted revocations. Single-flight: a call
/// while one runs makes that one run again. Run by the identity watcher on any `sys/identity*`
/// or `sys/revocation/` change, after the startup identity prewarm, periodically (to re-judge a
/// certificate issued in the future), and by [`revoke_key`].
pub(crate) fn refresh(ctx: &TaskCtx) {
    ctx.identity_ledger.fold.run(|| refresh_once(ctx));
}

/// A ticket for a fold that **starts after** this call: a caller that must see the fold's result before it goes on —
/// `GossipAgent::change_roots`, after the roots changed (identity-and-lifecycle I2) — takes one, then calls
/// [`refresh_answers`] until it is `true`. A fold that ran under the old roots and re-runs on its own would otherwise
/// finish after the caller had returned.
pub(crate) fn fold_ticket(ctx: &TaskCtx) -> u64 {
    ctx.identity_ledger.fold.ticket()
}

/// [`refresh`], then whether `ticket` is answered: a fold that started after it was taken has run to the end, **this
/// call's or one another thread is running**, which re-runs for it. Until 2026-11-21 the waiter accepted only a fold it
/// ran itself: while another thread's fold ran, each of its retries set `again`, so that fold re-ran for ever and the
/// waiter never ran one — a livelock that hung `an_often_rotated_peer_does_not_exhaust_the_kept_anchor_budget` (and
/// CI) for six hours whenever the identity watcher's fold had started first.
///
/// A caller that finds no fold running runs it, and leaves once a fold has answered its ticket: it hands the run to the
/// next caller that asks while it holds it ([`super::single_flight::SingleFlight::run_for`]). Until 2026-11-28 it kept
/// folding while anyone asked, and a thread asking every few µs held it there for ever (the mirror of the livelock).
pub(crate) fn refresh_answers(ctx: &TaskCtx, ticket: u64) -> bool {
    ctx.identity_ledger.fold.run_for(ticket, || refresh_once(ctx));
    ctx.identity_ledger.fold.answered(ticket)
}

/// [`refresh`] until a fold that started after this call has run whole, on any thread — for a caller that acts on
/// the fold's result at once (`revoke_key`: this node's own verifiers stop trusting the revoked key before it
/// returns; #822's confirm round). Unbounded, as the identity wait in `GossipAgent::change_roots`: only roots that
/// never stop changing can starve it.
#[cfg_attr(not(feature = "compliance"), allow(dead_code))]
pub(crate) fn refresh_through(ctx: &TaskCtx) {
    let ticket = fold_ticket(ctx);
    while !refresh_answers(ctx, ticket) {
        std::thread::yield_now();
    }
}

/// Fold until a fold that started after this call has run whole (the tests' one-call `refresh` returned at once
/// while the identity watcher's fold ran, and asserted on a fold that had not happened yet; #822's review, D).
/// Bounded at 30 s: synchronous, so no `tokio` timeout could interrupt it.
#[cfg(test)]
pub(crate) fn refresh_through_for_test(ctx: &TaskCtx) {
    let ticket = fold_ticket(ctx);
    let t = std::time::Instant::now();
    while !refresh_answers(ctx, ticket) {
        assert!(t.elapsed() < std::time::Duration::from_secs(30), "no identity fold answered in 30 s");
        std::thread::yield_now();
    }
}

/// Hold the identity fold on the calling thread for `held` — one pass that sleeps, with `holding` set for its length,
/// then quick passes while anyone asks — as a fold another thread is running holds it (SF-F1's test).
#[cfg(all(test, feature = "compliance"))]
pub(crate) fn hold_fold_for_test(ctx: &TaskCtx, held: std::time::Duration, holding: &std::sync::atomic::AtomicBool) {
    use std::sync::atomic::Ordering::SeqCst;
    // A fold already running (the watcher's) would take the request and run its own pass: ask until ours has run.
    let first = std::cell::Cell::new(true);
    while first.get() {
        ctx.identity_ledger.fold.run(|| {
            if first.replace(false) {
                holding.store(true, SeqCst);
                std::thread::sleep(held);
                holding.store(false, SeqCst);
            }
            true
        });
        std::thread::yield_now();
    }
}

/// One fold of every node; whether it ran to the end under one roots generation, and so answers the tickets it read
/// (`false`: the roots changed during it — mid-fold `again` is set and the caller folds again).
fn refresh_once(ctx: &TaskCtx) -> bool {
    #[cfg(test)]
    if let Some(plant) = ctx.identity_ledger.fold_plant.load_full() {
        plant();
    }
    let Some(tls) = ctx.tls.get() else { return true };
    let ledger = &ctx.identity_ledger;
    // I2, R4 (#768's M3): the whole fold is judged under one roots generation. If the roots change while it runs, the
    // node being folded merges nothing, no standing judged under the old roots is published, and the fold runs again.
    let g0 = tls.roots_generation();
    let mut rows = rows_by_node(ctx);
    let nodes = nodes_with_records(ctx, &rows);
    ledger.endorsed.only(&nodes);
    ledger.judged_records.only(&nodes);
    ledger.ca_ended.refused.only(&nodes);
    for node in &nodes {
        let rows = rows.remove(node).unwrap_or_default();
        let ahead = check_ahead(ctx, tls, node, &rows);
        #[cfg(test)]
        if let Some(plant) = ledger.between_reads.load_full() {
            plant(node);
        }
        if !judge_under(ctx, tls, node, g0, Some((rows, ahead))) {
            ledger.fold.ask_again();
            return false;
        }
        ctx.swim_health.certified(node);
    }
    // The roots changed after the last node: nothing is marked judged, and the fold did not answer a ticket. It asks
    // for another pass itself, as the two returns above do (SF-F1 review): before, it relied on the change of roots
    // asking, and a waiter whose ask was taken by this pass waited for the next trigger.
    if tls.roots_generation() != g0 {
        ledger.fold.ask_again();
        return false;
    }
    ctx.key_standing.set_judged_under(g0);
    true
}

/// Every certificate record of `node` this node has, wherever it is, unjudged: in the store, among those it keeps, and carried by the
/// revocations it counted. For reading history, where a certificate that has ended still says whose key it was.
#[cfg(feature = "compliance")]
pub(crate) fn certificates_of(ctx: &TaskCtx, node: &NodeId) -> Vec<Arc<[u8]>> {
    certificates_in(ctx, node, &NodeRows::of(ctx, node))
}

/// What the store holds of every node's certificates and revocations, for a reader of many nodes: a read for one node walks the store too.
#[cfg(feature = "compliance")]
pub(crate) struct AllRows(HashMap<NodeId, NodeRows>);

#[cfg(feature = "compliance")]
impl AllRows {
    pub(crate) fn of(ctx: &TaskCtx) -> Self {
        Self(rows_by_node(ctx))
    }

    /// Every node the store has a certificate or a revocation of.
    pub(crate) fn nodes(&self) -> impl Iterator<Item = &NodeId> {
        self.0.keys()
    }

    /// [`certificates_of`] of a node.
    pub(crate) fn certificates_of(&self, ctx: &TaskCtx, node: &NodeId) -> Vec<Arc<[u8]>> {
        certificates_in(ctx, node, self.0.get(node).unwrap_or(&NodeRows::default()))
    }
}

#[cfg(feature = "compliance")]
fn certificates_in(ctx: &TaskCtx, node: &NodeId, rows: &NodeRows) -> Vec<Arc<[u8]>> {
    let ledger = &ctx.identity_ledger;
    let mut found: Vec<Arc<[u8]>> = rows.certificates.iter().map(|(_, der)| der.to_vec().into()).collect();
    if let Some(kept) = ledger.anchors_seen.pin().get(node) {
        found.extend(kept.values().flat_map(|a| a.certs.iter()).map(|c| Arc::clone(&c.der)));
    }
    for r in counted_in(ctx, node, rows) {
        found.extend([r.revoker_record, r.revoked_record].map(Into::into));
    }
    if node == &ctx.node_id {
        found.extend(ledger.signed_stamps.load().iter().flat_map(|s| s.earlier()).map(|(record, _)| record.into()));
    }
    found
}

/// The revocations of `node`'s keys that count at this node, in one order everywhere: the transparency log's leaves, and what
/// `GET /gateway/identity/revoked` lists. Each proves itself.
#[cfg(any(feature = "compliance", feature = "gateway"))]
pub(crate) fn counted_revocations(ctx: &TaskCtx, node: &NodeId) -> Vec<SignedRevocation> {
    counted_in(ctx, node, &NodeRows::of(ctx, node))
}

/// [`counted_revocations`] of every node with a revocation in the local gossip view, or one this node remembers.
#[cfg(any(feature = "compliance", feature = "gateway"))]
pub(crate) fn all_counted_revocations(ctx: &TaskCtx) -> Vec<(NodeId, Vec<SignedRevocation>)> {
    let mut rows = rows_by_node(ctx);
    let mut nodes: HashSet<NodeId> = rows.iter().filter(|(_, r)| !r.revocations.is_empty()).map(|(n, _)| n.clone()).collect();
    nodes.extend(ctx.identity_ledger.ended.by_node.pin().keys().cloned());
    nodes.extend(ctx.identity_ledger.ca_ended.nodes());
    let mut nodes: Vec<NodeId> = nodes.into_iter().collect();
    nodes.sort_by_key(|n| n.to_string());
    nodes.into_iter().map(|n| { let counted = counted_in(ctx, &n, &rows.remove(&n).unwrap_or_default()); (n, counted) }).collect()
}

#[cfg(any(feature = "compliance", feature = "gateway"))]
fn counted_in(ctx: &TaskCtx, node: &NodeId, rows: &NodeRows) -> Vec<SignedRevocation> {
    let Some(tls) = ctx.tls.get() else { return Vec::new() };
    let mut out: Vec<SignedRevocation> = Vec::new();
    for c in fold_node(ctx, tls, node, tls.roots_generation(), rows, &Ahead::default()).map(|f| f.counted).unwrap_or_default() {
        if !out.contains(&c.signed) {
            out.push(c.signed);
        }
    }
    out.sort_by_cached_key(|r| (r.revocation.revoked_key, std::cmp::Reverse(r.revocation.kind), r.revoker(), r.revocation.stamp));
    out
}

// ── The owner's side ───────────────────────────────────────────────────────────────────────────

/// The keys this node can show it has held, without trusting a value any member can write: its
/// current key, its anchored keys (each a CA-issued certificate naming it), and the keys in its own
/// sealed identity record when that record's proof is signed by one of those (the final review's
/// finding 6 — never the raw `sys/identity/{self}`).
pub(crate) fn own_history(ctx: &TaskCtx) -> Vec<[u8; 32]> {
    let mut keys: Vec<[u8; 32]> = Vec::new();
    if let Some(t) = ctx.tls.get() {
        keys.push(t.verifying_key_bytes());
    }
    for k in ctx.identity_ledger.anchors_seen.pin().get(&ctx.node_id).map(|m| m.keys().copied().collect::<Vec<_>>()).unwrap_or_default() {
        if !keys.contains(&k) { keys.push(k); }
    }
    let sealed = mycelium_core::ops::kv_get(ctx, &format!("{}{}", mycelium_core::signal::kv_ns::IDENTITY_SIGNED, ctx.node_id));
    if let Some(bytes) = sealed
        && let Some((history, proof)) = super::helpers::parse_sealed_identity(&bytes)
        && let Some((signer, sig)) = super::helpers::parse_identity_proof(proof)
        && keys.contains(&signer)
        && mycelium_core::unenveloped::identity_history_is_by(&signer, history, &sig)
    {
        for k in super::helpers::parse_identity_keys(history) {
            if !keys.contains(&k) { keys.push(k); }
        }
    }
    keys
}

/// The key history this node republishes at start (the confirming review's N2): its current key, the
/// keys its own certificate records anchor (CA-checked), and the keys of its own sealed record when that
/// record's proof is signed by one of those — never the raw `sys/identity/{self}` value, which any
/// member can write. Runs before the identity is installed, so it takes the loaded `tls`.
pub(crate) fn own_history_at_start(ctx: &TaskCtx, tls: &mycelium_core::tls::NodeTls) -> Vec<[u8; 32]> {
    let current = tls.verifying_key_bytes();
    let mut keys = vec![current];
    for (p, der) in crate::store::scan_kv_prefix(&ctx.kv_state, &format!("{CERT_PREFIX}{}/", ctx.node_id)) {
        if let Some(k) = p.rsplit('/').next().and_then(parse_hex32)
            && let Some((key, _)) = judge_cert(ctx, tls, &ctx.identity_ledger, &ctx.node_id, &der, Some(k))
            && !keys.contains(&key)
        {
            keys.push(key);
        }
    }
    let sealed = mycelium_core::ops::kv_get(ctx, &format!("{}{}", mycelium_core::signal::kv_ns::IDENTITY_SIGNED, ctx.node_id));
    if let Some(bytes) = sealed
        && let Some((history, proof)) = super::helpers::parse_sealed_identity(&bytes)
        && let Some((signer, sig)) = super::helpers::parse_identity_proof(proof)
        && keys.contains(&signer)
        && mycelium_core::unenveloped::identity_history_is_by(&signer, history, &sig)
    {
        for k in super::helpers::parse_identity_keys(history) {
            if !keys.contains(&k) { keys.push(k); }
        }
    }
    keys
}

/// The newest issuance among this node's own certificates — its records in the store and the one
/// it runs with. A rotation issues strictly after it (`generate_rotation_after`). **Only records the CA made for this node
/// count**: any member can write under this node's prefix, and a date of its choosing would put the next key's first issue
/// so far ahead that no peer takes it. Nor does one dated ahead of this node's clock, which no peer has taken: a clock that ran
/// ahead once would otherwise date every later key.
pub(crate) fn own_newest_issuance(ctx: &CoreCtx) -> u64 {
    let issued = |record: &[u8]| NodeRecord::parse(record).ok().and_then(|r| r.identity.issued_ms);
    let mut newest = ctx.tls.get().map(|t| t.node_record()).filter(|r| !dated_ahead(ctx, r)).and_then(|r| issued(&r)).unwrap_or(0);
    for (_, der) in crate::store::scan_kv_prefix(&ctx.kv_state, &format!("{CERT_PREFIX}{}/", ctx.node_id)) {
        let ours = |tls: &Arc<mycelium_core::tls::NodeTls>| NodeRecord::parse(&der)
            .is_ok_and(|r| r.identity.node_uris.contains(&mycelium_core::tls::node_uri(&ctx.node_id)) && tls.verify_node_record(&r).1.is_ok());
        if !dated_ahead(ctx, &der) && ctx.tls.get().is_some_and(ours) && let Some(at) = issued(&der) {
            newest = newest.max(at);
        }
    }
    newest
}

/// How this node's own records say the key it is starting with ended, if they do: a key file restored from a backup, or
/// `key_pem` still naming a key that was replaced. Judged by the same fold as any peer's, over the store and the journal.
pub(crate) fn own_key_ended(ctx: &TaskCtx, tls: &mycelium_core::tls::NodeTls) -> Option<KeyEnd> {
    let current = tls.verifying_key_bytes();
    let folded = fold_node(ctx, tls, &ctx.node_id, tls.roots_generation(), &NodeRows::of(ctx, &ctx.node_id), &Ahead::default());
    folded.iter().flat_map(|f| &f.counted).filter(|c| c.revoked() == current).map(Candidate::end)
        .chain(ctx.identity_ledger.ca_ended.of(&ctx.node_id).all().get(&current).copied())
        .chain(ctx.identity_ledger.ended.of(&ctx.node_id).get(&current).copied())
        .reduce(KeyEnd::and)
}

/// Publish this node's certificate record for its current key, or keep the one already in the store where that stands over it
/// ([`stands_over`](mycelium_core::tls::stands_over)): so a renewed certificate is published at once, and a key's first issue is
/// never taken back. And take up for republishing every certificate record of a key it has held (the final review's finding 1).
pub(crate) fn publish_own_certificate(ctx: &TaskCtx, tls: &mycelium_core::tls::NodeTls) {
    let ledger = &ctx.identity_ledger;
    let current = tls.verifying_key_bytes();
    let path = cert_record_key(&ctx.node_id, &current);
    let uri = mycelium_core::tls::node_uri(&ctx.node_id);
    let valid = |der: &[u8], key: [u8; 32]| {
        NodeRecord::parse(der).is_ok_and(|r| r.identity.key == key && r.identity.node_uris.contains(&uri) && tls.verify_node_record(&r).1.is_ok())
    };
    let presented = tls.node_record();
    let renewed = |stored: &[u8]| valid(&presented, current)
        && (outlasts(&presented, stored) || matches!((NodeRecord::parse(&presented), NodeRecord::parse(stored)), (Ok(p), Ok(s)) if mycelium_core::tls::stands_over(&p, &s)));
    let der = match mycelium_core::ops::kv_get(ctx, &path) {
        // Not one dated by a clock that ran ahead: no peer believes it before its date.
        Some(stored) if valid(&stored, current) && !dated_ahead(ctx, &stored) && !renewed(&stored) => stored.to_vec(),
        _ => {
            let der = presented.clone();
            if mycelium_core::tls::record_ends_ms(&der).is_some_and(|ends| ends <= mycelium_core::sim_seam::wall_now_ms()) {
                super::renewal::warn_of_the_end(ctx, &der);
            } else if !valid(&der, current) {
                tracing::warn!(
                    node = %ctx.node_id,
                    "this node's certificate does not name it by URI (mycelium://<node>): it has no standing, so no revocation of its keys counts at upgraded peers — re-issue it (docs/guide/deprecations.md §39)"
                );
            }
            der
        }
    };
    ledger.publish_own(ctx, path, der);
    for (p, stored) in crate::store::scan_kv_prefix(&ctx.kv_state, &format!("{CERT_PREFIX}{}/", ctx.node_id)) {
        if let Some(k) = p.rsplit('/').next().and_then(parse_hex32)
            && valid(&stored, k)
            && !dated_ahead(ctx, &stored)
        {
            ledger.own(ctx, p.to_string(), stored.to_vec());
        }
    }
}

/// Whether `stored` is about to end and `presented` ends later. Then `presented` is published though the CA first certified the key
/// earlier by the other: a node that signs for itself and lost its files has such a pair. Peers keep the one they have until it
/// ends, and find the other in the store then.
fn outlasts(presented: &[u8], stored: &[u8]) -> bool {
    use mycelium_core::tls::record_ends_ms;
    let now = mycelium_core::sim_seam::wall_now_ms();
    matches!((record_ends_ms(presented), record_ends_ms(stored)), (Some(p), Some(s))
        if p > s && super::renewal::End::at(s, now) != super::renewal::End::Far)
}

/// [`publish_own_certificate`] where the certificate in the store is another than the one this node presents and is about to end,
/// or has. Without it the node's peers would believe it for nothing from then on, while it holds a good one.
pub(crate) fn publish_before_the_published_ends(ctx: &TaskCtx, tls: &mycelium_core::tls::NodeTls) {
    let path = cert_record_key(&ctx.node_id, &tls.verifying_key_bytes());
    let presented = tls.node_record();
    if mycelium_core::ops::kv_get(ctx, &path).is_some_and(|stored| stored != presented && outlasts(&presented, &stored)) {
        publish_own_certificate(ctx, tls);
    }
}

/// **This node's own certificate record, as the first frame on each connection it makes** (`NodeTls::own_record`). A peer
/// trusts this node's key by that record alone, never by the handshake, and a signed frame that came before it would be
/// refused and not sent again: it would wait for the peer's next state pull, a window of
/// `health_check_interval_secs × peer_eviction_intervals` (30 s at the defaults). The peer judges the record before it reads
/// on (`connection::judge_noted_records`).
///
/// The frame is the store's own entry, unsigned as the record always leaves (it proves itself). It goes to that peer and no
/// further, so a reconnect floods nothing, and under a nonce drawn from the operating system: a peer drops a frame whose
/// nonce it has seen, so one a member could work out it could also use first.
pub(crate) fn own_certificate_frame(ctx: &TaskCtx) -> Option<bytes::Bytes> {
    let tls = ctx.tls.get()?;
    let path = cert_record_key(&ctx.node_id, &tls.verifying_key_bytes());
    let (value, timestamp) = ctx.kv_state.store.pin().get(path.as_str()).and_then(|e| e.data.clone().map(|d| (d, e.timestamp)))?;
    #[cfg(test)]
    let value = ctx.identity_ledger.first_record_plant.load().as_ref().map_or(value, |v| v.to_vec().into());
    let nonce = mycelium_core::sim_seam::input("identity/own-record-nonce", "os_random_u64", || mycelium_core::sim_seam::os_random_u64().map(|n| n.to_string()).unwrap_or_default());
    let update = crate::framing::GossipUpdate {
        nonce: nonce.parse::<u64>().ok()?.max(1),
        sender: ctx.node_id.id_hash(),
        ttl: 1,
        is_tombstone: false,
        timestamp,
        key: Arc::from(path),
        value,
    };
    // signed-dispatch: allow (a certificate record proves itself, and leaves unsigned from every door)
    Some(mycelium_core::codec::wire_to_bytes(&crate::framing::WireMessage::Data(update)))
}

/// At start: take up this node's own revocations, so each is written again when it is missing or overwritten. Never one of the
/// key it signs with.
pub(crate) fn adopt_own_revocations(ctx: &TaskCtx) {
    let Some(tls) = ctx.tls.get() else { return };
    let current = tls.verifying_key_bytes();
    let Some(folded) = fold_node(ctx, tls, &ctx.node_id, tls.roots_generation(), &NodeRows::of(ctx, &ctx.node_id), &Ahead::default()) else { return };
    for c in folded.counted.into_iter().filter(|c| c.revoked() != current) {
        ctx.identity_ledger.publish_own(ctx, c.path, c.bytes);
    }
}

/// Republish each of this node's own records that is missing from the store or holds other bytes. Under
/// `IdentityLedger::own_lock`, so the registration it compares with is the one this node last wrote.
pub(crate) fn republish_own(ctx: &CoreCtx, ledger: &IdentityLedger) -> usize {
    let mut n = 0;
    {
        let _order = ledger.own_lock.lock().unwrap_or_else(std::sync::PoisonError::into_inner);
        for (path, bytes) in ledger.own_records.pin().iter() {
            if mycelium_core::ops::kv_get(ctx, path).as_deref() != Some(bytes.as_slice()) {
                let _ = mycelium_core::ops::kv_set_over(ctx, Arc::from(path.as_str()), bytes::Bytes::from(bytes.clone()));
                n += 1;
            }
        }
    }
    if n > 0 {
        tracing::warn!(records = n, "republished this node's own certificate or revocation records (missing or overwritten)");
    }
    n
}

/// This node's certificate record for `key`, one of its earlier keys, wherever it still is: with its signed stamps, among the
/// certificates it keeps, or in the store. As issued: the certificate may have ended. `None` for a key the CA never made a
/// certificate of for this node.
#[cfg(feature = "compliance")]
fn own_earlier_record(ctx: &TaskCtx, tls: &mycelium_core::tls::NodeTls, key: &[u8; 32]) -> Option<Vec<u8>> {
    own_earlier_records(ctx, tls).remove(key).map(|(record, _)| record)
}

/// Every such record, by key, with when the key was first certified.
fn own_earlier_records(ctx: &TaskCtx, tls: &mycelium_core::tls::NodeTls) -> HashMap<[u8; 32], (Vec<u8>, u64)> {
    let ledger = &ctx.identity_ledger;
    let (current, uri) = (tls.verifying_key_bytes(), mycelium_core::tls::node_uri(&ctx.node_id));
    let mut found: Vec<Vec<u8>> = ledger.signed_stamps.load().iter().flat_map(|s| s.earlier()).map(|(record, _)| record).collect();
    if let Some(kept) = ledger.anchors_seen.pin().get(&ctx.node_id) {
        found.extend(kept.values().flat_map(|a| a.certs.iter()).map(|c| c.der.to_vec()));
    }
    found.extend(crate::store::scan_kv_prefix(&ctx.kv_state, &format!("{CERT_PREFIX}{}/", ctx.node_id)).into_iter().map(|(_, der)| der.to_vec()));
    let mut out = HashMap::new();
    for record in found {
        let Ok(read) = NodeRecord::parse(&record) else { continue };
        let (key, first) = (read.identity.key, read.first_issued_ms);
        if key != current && !out.contains_key(&key) && read.identity.node_uris.contains(&uri) && tls.verify_node_record_as_issued(&read).1.is_ok() {
            out.insert(key, (record, first));
        }
    }
    out
}

/// **Retire every key this node replaced**: each older key the CA certified for it, that no record has ended yet. Run at start,
/// where a new key is first used, and whenever this node's records change, since without `[persistence]` an earlier
/// certificate comes back only from the peers. A rotation retires its own ([`retire`]), and holds `identity_owner` meanwhile.
pub(crate) fn retire_replaced(ctx: &TaskCtx) -> usize {
    let Some(tls) = ctx.tls.get() else { return 0 };
    let Ok(_owner) = ctx.identity_ledger.identity_owner.try_lock() else { return 0 };
    let Ok(own_first) = NodeRecord::parse(&tls.node_record()).map(|r| r.first_issued_ms) else { return 0 };
    let ended = ctx.identity_ledger.ended.of(&ctx.node_id);
    let mut n = 0;
    for (key, (record, first)) in own_earlier_records(ctx, tls) {
        if first < own_first && !ended.contains_key(&key) {
            let highest = ctx.identity_ledger.signed_stamps.load().as_ref().and_then(|s| s.highest_of(&key));
            n += usize::from(retire(ctx, tls, record, highest));
        }
    }
    n
}

/// Write the record that retires the key `record` certifies. `highest`: the last stamp that key signed, where this node still
/// knows it; otherwise the cut-off is now. **Never below what the key signed**: a later reader drops what is stamped after it.
pub(crate) fn retire(ctx: &TaskCtx, tls: &mycelium_core::tls::NodeTls, record: Vec<u8>, highest: Option<u64>) -> bool {
    let now = ctx.hlc.tick();
    let cut_off = highest.unwrap_or(now);
    let written = write_end(ctx, tls, record, RevocationKind::Retired, cut_off, now, None);
    if let Some(key) = written {
        tracing::info!(key = %hex32(&key), "this node's earlier key is retired: it signs nothing more for this node");
    } else {
        tracing::warn!("this node could not write the record that retires its earlier key: that key stays good until its certificate ends");
    }
    written.is_some()
}

/// Sign and publish one end of the key `record` certifies; the key. One already at its path with a cut-off as early stays.
fn write_end(ctx: &TaskCtx, tls: &mycelium_core::tls::NodeTls, record: Vec<u8>, kind: RevocationKind, cut_off: u64, now: u64, reason: Option<String>) -> Option<[u8; 32]> {
    let signed = SignedRevocation::sign(tls.fleet(), &tls.identity_pair(), Ending {
        node: &ctx.node_id,
        kind,
        cut_off,
        // A stamp this node signed while its clock ran ahead can be later than its clock says now.
        stamp: now.max(cut_off),
        reason,
        revoker_record: tls.node_record(),
        revoked_record: record,
    })?;
    let path = signed.path();
    ctx.identity_ledger.publish_own_unless(ctx, &path, signed.encode().to_vec(), |held| {
        candidate(&ctx.node_id, &path, held).is_some_and(|c| c.signed.verify_signature(tls.fleet()) && c.signed.revocation.cut_off <= cut_off)
    });
    // This node's own word: counted now, and not when a fold comes to it behind whatever others have written there.
    if let Some(c) = candidate(&ctx.node_id, &path, &signed.encode()) {
        ctx.identity_ledger.record_counted(&ctx.node_id, &c);
    }
    Some(signed.revocation.revoked_key)
}

/// **Call one of this node's earlier keys stolen** as of `stolen_since_ms` (wall clock, ms). Refuses the key this node signs
/// with (replace it first), one that is not this node's, and a time to come. Returns the time that holds: an earlier one said
/// before stands. In force on this node when it returns; it blocks until a fold has run.
#[cfg(feature = "compliance")]
pub(crate) fn revoke_key(ctx: &TaskCtx, revoked_key: [u8; 32], stolen_since_ms: u64, reason: Option<String>) -> Result<u64, crate::error::GossipError> {
    use crate::error::GossipError::InvalidField;
    let tls = ctx.tls.get().ok_or(InvalidField { field: "tls", reason: "revocation requires the tls identity (set GossipConfig::tls)".into() })?;
    refuse_time_to_come(stolen_since_ms)?;
    if reason.as_ref().is_some_and(|why| why.len() > super::revocation_record::MAX_REVOCATION_REASON) {
        return Err(InvalidField { field: "reason", reason: format!("longer than {} bytes", super::revocation_record::MAX_REVOCATION_REASON) });
    }
    if revoked_key == tls.verifying_key_bytes() {
        return Err(InvalidField {
            field: "revoked_key",
            reason: "this is the key this node signs with; revoking it would leave the node with no key its peers trust. Replace it \
                     first: rotate_identity where the CA's key is on the node, otherwise a new key from `mycelium tls issue` and a \
                     restart. Then revoke the old key, or use rotate_identity_on_compromise, which does both".into(),
        });
    }
    let record = own_earlier_record(ctx, tls, &revoked_key).ok_or_else(|| InvalidField {
        field: "revoked_key",
        reason: "this node holds no certificate that its fleet's CA made for that key and this node: a node revokes only its own \
                 keys, and shows each one's certificate".into(),
    })?;
    let rank = |r: &[u8]| NodeRecord::parse(r).map_or(0, |r| r.first_issued_ms);
    if rank(&record) >= rank(&tls.node_record()) {
        return Err(InvalidField { field: "revoked_key", reason: "the CA certified that key after the one this node signs with, so this node cannot revoke it".into() });
    }
    let since = mycelium_core::hlc::pack(stolen_since_ms, 0);
    let holds = ctx.identity_ledger.ended.of(&ctx.node_id).get(&revoked_key).and_then(|e| e.stolen).filter(|held| *held <= since);
    if holds.is_none() {
        write_end(ctx, tls, record, RevocationKind::Stolen, since, ctx.hlc.tick(), reason)
            .ok_or_else(|| InvalidField { field: "revoked_key", reason: "the revocation could not be signed".into() })?;
    }
    // This node's own verifiers stop at once, not when the watcher next runs: a fold that started after the record was
    // written has run before this returns, even while the watcher's fold, woken by the write, holds the fold.
    refresh_through(ctx);
    Ok(mycelium_core::hlc::physical_ms(holds.unwrap_or(since)))
}

/// One of this node's keys, as an operator about to call one stolen is shown it.
#[cfg(feature = "compliance")]
#[derive(Debug, serde::Serialize)]
pub(crate) struct OwnKey {
    /// The Ed25519 half, 64 hex digits: what a revocation names.
    revoked_key: String,
    /// The pair's id, as `mycelium tls show` has it.
    key_id: Option<String>,
    /// When the CA first certified it, ms since 1970.
    first_issued_ms: u64,
    /// This node signs with it now, so it does not revoke it ([`revoke_key`]).
    in_use: bool,
    /// The last moment it may have signed, ms since 1970, where it was replaced or called stolen.
    #[serde(skip_serializing_if = "Option::is_none")]
    cut_off_ms: Option<u64>,
    /// Since when it is called stolen, ms since 1970.
    #[serde(skip_serializing_if = "Option::is_none")]
    stolen_since_ms: Option<u64>,
}

/// Every key this node holds a certificate of, its fleet's CA made for it: the one in use, and the earlier ones, the newest first.
#[cfg(feature = "compliance")]
pub(crate) fn own_keys(ctx: &TaskCtx) -> Vec<OwnKey> {
    let Some(tls) = ctx.tls.get() else { return Vec::new() };
    let ended = ctx.identity_ledger.ended.of(&ctx.node_id);
    let in_use = tls.node_record();
    let mut keys: Vec<OwnKey> = own_earlier_records(ctx, tls).into_values().map(|(record, _)| (record, false)).chain([(in_use, true)])
        .filter_map(|(record, in_use)| {
            let read = NodeRecord::parse(&record).ok()?;
            let end = ended.get(&read.identity.key);
            Some(OwnKey {
                revoked_key: hex32(&read.identity.key),
                key_id: read.pair().map(|k| k.id().to_string()),
                first_issued_ms: read.first_issued_ms,
                in_use,
                cut_off_ms: end.map(|e| mycelium_core::hlc::physical_ms(e.cut_off)),
                stolen_since_ms: end.and_then(|e| e.stolen).map(mycelium_core::hlc::physical_ms),
            })
        })
        .collect();
    keys.sort_by_key(|k| std::cmp::Reverse((k.in_use, k.first_issued_ms)));
    keys
}

/// A theft is in the past. Checked before a rotation starts, too.
#[cfg(feature = "compliance")]
pub(crate) fn refuse_time_to_come(stolen_since_ms: u64) -> Result<(), crate::error::GossipError> {
    if stolen_since_ms <= mycelium_core::sim_seam::wall_now_ms() {
        return Ok(());
    }
    Err(crate::error::GossipError::InvalidField { field: "stolen_since_ms", reason: "the time is still to come: give the last moment the key was certainly safe".into() })
}

#[cfg(test)]
mod tests {
    use super::*;
    fn fixture(file: &str) -> Vec<(String, Vec<u8>)> {
        let path = std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("tests/fixtures/persistence/identity-journal-v1").join(file);
        std::fs::read_to_string(path).unwrap().lines().map(|l| {
            let (name, hex) = l.split_once(' ').unwrap();
            (name.to_string(), (0..hex.len()).step_by(2).map(|i| u8::from_str_radix(&hex[i..i + 2], 16).unwrap()).collect())
        }).collect()
    }

    /// **#805's review F6: the revocation journal's entries are pinned.** Each variant encodes to the golden bytes and the
    /// golden bytes decode to it; a reader with only the variants before I2's PR 2a (an older binary) refuses `Anchor` —
    /// which it skips, with its warning — and reads the others. A variant reordered or inserted in the middle fails here.
    /// Seen failing first with `Anchor` moved before `Saturated`.
    #[test]
    fn the_identity_journal_entries_are_pinned() {
        #[derive(serde::Deserialize)]
        #[allow(dead_code)]
        enum Before { Counted { node: String, path: String, bytes: Vec<u8> }, Saturated { node: String } }
        let node = "127.0.0.1:9000".to_string();
        let entries = [
            ("Counted", JournalEntry::Counted { node: node.clone(), path: "sys/revocation/127.0.0.1:9000/aa/bb".into(), bytes: vec![1, 2, 3] }),
            ("Saturated", JournalEntry::Saturated { node: node.clone() }),
            ("Anchor", JournalEntry::Anchor { node: node.clone(), der: vec![4, 5, 6] }),
            ("EndedByCa", JournalEntry::EndedByCa { bytes: vec![7, 8, 9] }),
            ("Standing", JournalEntry::Standing { bytes: vec![10, 11, 12] }),
        ];
        let golden = fixture("revocations.hex");
        assert_eq!(golden.len(), entries.len(), "one line per variant");
        for ((name, entry), (gname, bytes)) in entries.iter().zip(&golden) {
            assert_eq!(name, gname);
            assert_eq!(&mycelium_core::serde_fixint::to_vec(entry).unwrap(), bytes, "{name} encodes to the golden bytes");
            let back: JournalEntry = mycelium_core::serde_fixint::from_slice(bytes).unwrap();
            assert_eq!(mycelium_core::serde_fixint::to_vec(&back).unwrap(), *bytes, "{name} decodes back");
            let old = mycelium_core::serde_fixint::from_slice::<Before>(bytes);
            assert_eq!(old.is_ok(), !matches!(*name, "Anchor" | "EndedByCa" | "Standing"), "an older reader reads {name}: {}", old.is_ok());
        }
    }

    fn temp_journal(tag: &str) -> std::path::PathBuf {
        let dir = std::env::temp_dir().join(format!("myc-i2-anchor-journal-{tag}-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        dir.join("revocations.journal")
    }

    fn digest(der: &[u8]) -> [u8; 32] {
        sha256(der)
    }

    /// **#805's confirm round N1 (and F2): a caller waits per certificate, whichever fold started its append.** The
    /// append of X is held, and fails, as an append started before the caller began; the caller's re-fold offers X again,
    /// which starts nothing (it is in flight), and the wait for X does not answer while X is in flight — not even once a
    /// later append finishes — and then answers `false`, X not journaled. The reviewer's probe. Seen failing first with
    /// the wait counting only the appends numbered after its mark: it answered `true` at once.
    #[tokio::test]
    async fn a_kept_anchor_in_flight_before_the_wait_is_waited_for() {
        let ledger = IdentityLedger::default();
        ledger.open_journal(&temp_journal("inflight")).unwrap();
        let n: NodeId = "127.0.0.1:9100".parse().unwrap();
        let (x, y) = ([1u8; 8], [2u8; 8]);
        let before = ledger.anchor_mark();
        ledger.hook_appends_for_test(Some(before), Some(before));
        ledger.journal_anchor(&n, &x);
        ledger.journal_anchor(&n, &x);
        assert_eq!(ledger.anchor_mark(), before + 1, "re-offered while in flight: no second append");
        let only_x = [(n.clone(), digest(&x))];
        let wait = ledger.anchors_durable_for(&only_x);
        tokio::pin!(wait);
        assert!(tokio::time::timeout(std::time::Duration::from_millis(100), &mut wait).await.is_err(), "X in flight: no answer");
        ledger.journal_anchor(&n, &y);
        assert!(ledger.anchors_durable_for(&[(n.clone(), digest(&y))]).await, "Y durable on its own");
        assert!(tokio::time::timeout(std::time::Duration::from_millis(100), &mut wait).await.is_err(), "a later append finishing first satisfies nothing");
        let answered = loop {
            ledger.release_held_for_test();
            if let Ok(a) = tokio::time::timeout(std::time::Duration::from_millis(20), &mut wait).await {
                break a;
            }
        };
        assert!(!answered, "X's append failed: not durable");
        assert!(!ledger.anchor_journaled_for_test(&n, &x));
        assert!(ledger.anchors_durable_for(&[(n.clone(), digest(&y))]).await, "X's failure is X's alone");
        assert_eq!(ledger.anchor_append_failed.load(Ordering::Relaxed), 1, "counted");
    }

    /// **#805's last item: an append task that panics settles its certificate as failed.** The task panics before it
    /// appends; the drop guard takes the certificate out of the in-flight set, counts the failure and wakes the waiters,
    /// so the wait answers `false` and a later offer, after the backoff, journals it. Seen failing first with the guard's
    /// `Drop` removed: the certificate stayed in flight and the wait never answered.
    #[tokio::test]
    async fn a_panicking_anchor_append_settles_as_failed() {
        let ledger = IdentityLedger::default();
        ledger.open_journal(&temp_journal("panic")).unwrap();
        let n: NodeId = "127.0.0.1:9103".parse().unwrap();
        let x = [9u8; 8];
        let first = ledger.anchor_mark();
        ledger.panic_append_for_test(first);
        ledger.journal_anchor(&n, &x);
        let only_x = [(n.clone(), digest(&x))];
        let answered = tokio::time::timeout(std::time::Duration::from_secs(3), ledger.anchors_durable_for(&only_x)).await;
        assert_eq!(answered.ok(), Some(false), "the wait answers, and says not durable");
        assert_eq!(ledger.anchor_append_failed.load(Ordering::Relaxed), 1, "counted as a failure");
        tokio::time::sleep(std::time::Duration::from_millis(1_100)).await;
        ledger.journal_anchor(&n, &x);
        assert!(ledger.anchors_durable_for(&only_x).await, "retried after the backoff, durable");
    }

    /// **#805's confirm round N3: a failed append backs off.** Right after X's append failed, offering it again starts no
    /// append; once its backoff (1 s for a first failure) has passed, it does, and X is journaled. Seen failing first with
    /// the backoff check removed: the retry started at once.
    #[tokio::test]
    async fn a_failed_anchor_append_is_retried_only_after_its_backoff() {
        let ledger = IdentityLedger::default();
        ledger.open_journal(&temp_journal("backoff")).unwrap();
        let n: NodeId = "127.0.0.1:9101".parse().unwrap();
        let x = [3u8; 8];
        let first = ledger.anchor_mark();
        ledger.hook_appends_for_test(None, Some(first));
        ledger.journal_anchor(&n, &x);
        assert!(!ledger.anchors_durable_for(&[(n.clone(), digest(&x))]).await, "failed");
        ledger.journal_anchor(&n, &x);
        assert_eq!(ledger.anchor_mark(), first + 1, "inside the backoff: no retry");
        tokio::time::sleep(std::time::Duration::from_millis(1_100)).await;
        ledger.journal_anchor(&n, &x);
        assert_eq!(ledger.anchor_mark(), first + 2, "after the backoff: retried");
        assert!(ledger.anchors_durable_for(&[(n.clone(), digest(&x))]).await, "durable");
    }

    fn key_of(i: usize) -> [u8; 32] {
        let mut k = [0u8; 32];
        k[..8].copy_from_slice(&(i as u64).to_le_bytes());
        k
    }

    fn cert_of(i: usize) -> [u8; 8] {
        let mut c = [0xABu8; 8];
        c[..2].copy_from_slice(&(i as u16).to_le_bytes());
        c
    }

    /// Keep and journal certificates `range` of `n`, and wait until each is durable.
    async fn keep_and_journal(ledger: &IdentityLedger, n: &NodeId, range: std::ops::Range<usize>) {
        for i in range.clone() {
            ledger.keep_raw_for_test(n, key_of(i), &cert_of(i), true);
            ledger.journal_anchor(n, &cert_of(i));
        }
        let all: Vec<(NodeId, [u8; 32])> = range.map(|i| (n.clone(), digest(&cert_of(i)))).collect();
        assert!(ledger.anchors_durable_for(&all).await);
    }

    async fn until_true(what: &str, f: impl Fn() -> bool) {
        for _ in 0..400 {
            if f() {
                return;
            }
            tokio::time::sleep(std::time::Duration::from_millis(10)).await;
        }
        panic!("timed out: {what}");
    }

    /// **A caller waiting for a fold is answered by the fold another thread is running** (the CI hang of 2026-11-21:
    /// `an_often_rotated_peer_does_not_exhaust_the_kept_anchor_budget` ran until the six-hour limit, twice). A fold is
    /// running on one thread, slowed by a plant, when a caller on another asks for a fold that starts after its call —
    /// as `change_roots` and the succession tests' `refold` do while the identity watcher folds. The caller is answered,
    /// and the running fold stops after the one re-run it owes. Seen failing first with the waiter accepting only a
    /// fold it ran itself (`while !refresh_now(ctx) {}`): each retry set `again`, the running fold re-ran on every
    /// pass, and neither thread returned (a livelock, the answer timing out here with hundreds of folds run).
    #[tokio::test(flavor = "multi_thread", worker_threads = 2)]
    async fn a_waiter_is_answered_by_a_fold_another_thread_is_running() {
        let agent = crate::GossipAgent::new(NodeId::new("127.0.0.1", crate::test_util::alloc_port()).unwrap(), crate::config::GossipConfig::default());
        let ctx = Arc::clone(agent.task_ctx_for_tests());
        let folds = Arc::new(AtomicU64::new(0));
        let (started_tx, started_rx) = std::sync::mpsc::channel::<()>();
        let started_tx = std::sync::Mutex::new(Some(started_tx));
        let f = Arc::clone(&folds);
        ctx.identity_ledger.fold_plant.store(Some(Arc::new(Box::new(move || {
            f.fetch_add(1, Ordering::SeqCst);
            if let Some(tx) = started_tx.lock().unwrap().take() {
                let _ = tx.send(());
            }
            // Long beside a waiter's retry, as a fold over forty certificates is.
            std::thread::sleep(std::time::Duration::from_millis(20));
        }))));
        let (done_tx, done_rx) = std::sync::mpsc::channel::<&'static str>();
        let (c1, d1) = (Arc::clone(&ctx), done_tx.clone());
        std::thread::spawn(move || {
            refresh(&c1);
            let _ = d1.send("the running fold");
        });
        started_rx.recv_timeout(std::time::Duration::from_secs(10)).expect("the first fold started");
        let (c2, d2) = (Arc::clone(&ctx), done_tx);
        std::thread::spawn(move || {
            let ticket = fold_ticket(&c2);
            while !refresh_answers(&c2, ticket) {
                std::thread::yield_now();
            }
            let _ = d2.send("the waiter");
        });
        for _ in 0..2 {
            let who = done_rx.recv_timeout(std::time::Duration::from_secs(10));
            assert!(who.is_ok(), "both returned within 10 s (folds run: {}): a waiter and a running fold livelocked", folds.load(Ordering::SeqCst));
        }
        ctx.identity_ledger.fold_plant.store(None);
        assert!(folds.load(Ordering::SeqCst) <= 4, "the running fold re-ran for the waiter a bounded number of times, not for ever ({} folds)", folds.load(Ordering::SeqCst));
    }

    /// **A waiter that runs the fold itself leaves once its ticket is answered, while another thread asks without
    /// pause** (the mirror of the test above; the `tickets_are_answered_under_a_busy_fold_and_changing_roots` hang,
    /// 2026-11-28). The waiter finds no fold running and runs one; its first fold starts a thread that calls
    /// [`refresh`] in a loop and waits until that thread has asked. Each fold is slowed to 2 ms, so a request is
    /// always waiting when one ends. The waiter returns within 10 s, having run at most three folds itself, and the
    /// asking thread's requests are still folded after the waiter left (by that thread, which took the run over).
    /// Seen failing first on `01bb75b2`: the waiter, holding the run, re-ran it for every request and never returned
    /// to its own answered ticket ("the waiter did not return in 10 s", hundreds of folds on the waiter's thread).
    #[tokio::test(flavor = "multi_thread", worker_threads = 2)]
    async fn a_waiter_holding_the_fold_leaves_when_answered_while_another_thread_asks() {
        use std::sync::atomic::AtomicBool;
        let agent = crate::GossipAgent::new(NodeId::new("127.0.0.1", crate::test_util::alloc_port()).unwrap(), crate::config::GossipConfig::default());
        let ctx = Arc::clone(agent.task_ctx_for_tests());
        let waiter_folds = Arc::new(AtomicU64::new(0));
        let other_folds = Arc::new(AtomicU64::new(0));
        let asks = Arc::new(AtomicU64::new(0));
        let stop = Arc::new(AtomicBool::new(false));
        let waiter_thread: Arc<std::sync::OnceLock<std::thread::ThreadId>> = Arc::new(std::sync::OnceLock::new());
        let asker: Arc<std::sync::Mutex<Option<std::thread::JoinHandle<()>>>> = Arc::new(std::sync::Mutex::new(None));
        let (wt, wf, of, a, st, ak, c) =
            (Arc::clone(&waiter_thread), Arc::clone(&waiter_folds), Arc::clone(&other_folds), Arc::clone(&asks), Arc::clone(&stop), Arc::clone(&asker), Arc::downgrade(&ctx));
        ctx.identity_ledger.fold_plant.store(Some(Arc::new(Box::new(move || {
            if Some(&std::thread::current().id()) != wt.get() {
                of.fetch_add(1, Ordering::SeqCst);
                std::thread::sleep(std::time::Duration::from_millis(2));
                return;
            }
            if wf.fetch_add(1, Ordering::SeqCst) == 0 && let Some(c) = c.upgrade() {
                // The waiter holds the fold: start a thread that asks without pause, and wait until it has asked.
                let (a2, st2) = (Arc::clone(&a), Arc::clone(&st));
                *ak.lock().unwrap() = Some(std::thread::spawn(move || {
                    while !st2.load(Ordering::SeqCst) {
                        refresh(&c);
                        a2.fetch_add(1, Ordering::SeqCst);
                        std::thread::yield_now();
                    }
                }));
                let t = std::time::Instant::now();
                while a.load(Ordering::SeqCst) == 0 && t.elapsed() < std::time::Duration::from_secs(10) {
                    std::thread::yield_now();
                }
            }
            std::thread::sleep(std::time::Duration::from_millis(2));
        }))));
        let (done_tx, done_rx) = std::sync::mpsc::channel::<()>();
        let (c2, wt2) = (Arc::clone(&ctx), Arc::clone(&waiter_thread));
        let waiter = std::thread::spawn(move || {
            let _ = wt2.set(std::thread::current().id());
            let ticket = fold_ticket(&c2);
            while !refresh_answers(&c2, ticket) {
                std::thread::yield_now();
            }
            let _ = done_tx.send(());
        });
        let returned = done_rx.recv_timeout(std::time::Duration::from_secs(10));
        let (by_waiter, asked) = (waiter_folds.load(Ordering::SeqCst), asks.load(Ordering::SeqCst));
        let other_before = other_folds.load(Ordering::SeqCst);
        if returned.is_ok() {
            // The asking thread's requests are folded after the waiter left: by that thread, now the run's holder.
            let t = std::time::Instant::now();
            while other_folds.load(Ordering::SeqCst) <= other_before && t.elapsed() < std::time::Duration::from_secs(10) {
                std::thread::yield_now();
            }
        }
        let other_after = other_folds.load(Ordering::SeqCst);
        stop.store(true, Ordering::SeqCst);
        let handle = asker.lock().unwrap().take();
        if let Some(h) = handle {
            h.join().unwrap();
        }
        waiter.join().unwrap();
        ctx.identity_ledger.fold_plant.store(None);
        assert!(returned.is_ok(), "the waiter did not return in 10 s: it held the fold for every other request ({by_waiter} folds on its thread, {asked} asks)");
        assert!(asked > 0, "the asking thread asked while the waiter held the fold");
        assert!(by_waiter <= 3, "the waiter left within two folds of the one that answered it ({by_waiter} folds on its thread)");
        assert!(other_after > other_before, "the requests made after the waiter left were folded ({other_before} → {other_after} folds on other threads)");
    }

    /// **A fold that asks for its own fold, on the thread that holds it, is a request, not a hang** (the review of the
    /// hand-over, 2026-11-28). A waiter holds the fold; its first two folds call [`refresh`] from inside the fold, on its
    /// own thread. Each nested call records a request and returns at once, and the holder folds once more for it: three
    /// folds, and the waiter returns. Seen failing first on `cd3cdec2`: in the second fold the holder had offered the run
    /// (its ticket was answered), the nested call accepted its own thread's offer and waited for itself to hand it over
    /// ("the waiter did not return in 10 s").
    #[tokio::test(flavor = "multi_thread", worker_threads = 2)]
    async fn a_fold_that_asks_for_its_own_fold_on_the_holding_thread_returns() {
        let agent = crate::GossipAgent::new(NodeId::new("127.0.0.1", crate::test_util::alloc_port()).unwrap(), crate::config::GossipConfig::default());
        let ctx = Arc::clone(agent.task_ctx_for_tests());
        let folds = Arc::new(AtomicU64::new(0));
        let (f, c) = (Arc::clone(&folds), Arc::downgrade(&ctx));
        ctx.identity_ledger.fold_plant.store(Some(Arc::new(Box::new(move || {
            if f.fetch_add(1, Ordering::SeqCst) < 2 && let Some(c) = c.upgrade() {
                refresh(&c);
            }
        }))));
        let (done_tx, done_rx) = std::sync::mpsc::channel::<()>();
        let c2 = Arc::clone(&ctx);
        std::thread::spawn(move || {
            let ticket = fold_ticket(&c2);
            while !refresh_answers(&c2, ticket) {
                std::thread::yield_now();
            }
            let _ = done_tx.send(());
        });
        let returned = done_rx.recv_timeout(std::time::Duration::from_secs(10));
        let n = folds.load(Ordering::SeqCst);
        ctx.identity_ledger.fold_plant.store(None);
        assert!(returned.is_ok(), "the waiter did not return in 10 s: a nested call waited for its own thread ({n} folds)");
        assert_eq!(n, 3, "each nested call's request was folded, once");
    }

    /// **#805's confirm round N3, under the decision of 2026-11-17: a node keeping more than the budget at once is still
    /// refused by name, once per certificate.** A node's 32 kept certificates are journaled; a 33rd kept beside them,
    /// offered on fold after fold, is refused, warned and counted once, and no compaction runs: nothing in the journal
    /// is dead. Seen failing first with the refusal counted on every offer (N3), and with the budget treating every
    /// full journal as compactable (the refusal never counted).
    #[tokio::test]
    async fn a_certificate_past_the_anchor_budget_is_counted_once() {
        let ledger = IdentityLedger::default();
        ledger.open_journal(&temp_journal("budget")).unwrap();
        let n: NodeId = "127.0.0.1:9102".parse().unwrap();
        keep_and_journal(&ledger, &n, 0..ANCHOR_JOURNAL_PER_NODE).await;
        let extra = cert_of(900);
        ledger.keep_raw_for_test(&n, key_of(900), &extra, true);
        for _ in 0..3 {
            ledger.journal_anchor(&n, &extra);
        }
        assert_eq!(ledger.anchor_journal_refused.load(Ordering::Relaxed), 1, "once per certificate");
        assert!(!ledger.anchors_durable_for(&[(n.clone(), digest(&extra))]).await, "not durable: in memory only");
        tokio::time::sleep(std::time::Duration::from_millis(50)).await;
        assert_eq!(ledger.compaction.removed.load(Ordering::Relaxed), 0, "every journaled anchor is kept: nothing to compact");
        assert_eq!(ledger.anchors_journaled_count_for_test(&n), ANCHOR_JOURNAL_PER_NODE);
    }

    /// **#926: an anchor dropped while its append is in flight is not a node keeping more than the budget.** The append
    /// of N's first certificate is held — a stalled disk — while 31 more are journaled; N then stops keeping the first
    /// and keeps a new one, which meets a full budget with nothing journaled dead. Nothing is refused: the held append
    /// becomes a dead record once it settles, the next offer compacts it out, and the one after journals the new
    /// certificate. Seen failing first without the in-flight check: the new certificate was refused and counted (an
    /// often-rotated peer under a 6 s stall before the journal's first append had eight refused).
    #[tokio::test]
    async fn an_anchor_dropped_while_its_append_is_in_flight_refuses_nothing() {
        let ledger = IdentityLedger::default();
        ledger.open_journal(&temp_journal("inflight-dead")).unwrap();
        let n: NodeId = "127.0.0.1:9108".parse().unwrap();
        ledger.hook_appends_for_test(Some(ledger.anchor_mark()), None);
        ledger.keep_raw_for_test(&n, key_of(0), &cert_of(0), true);
        ledger.journal_anchor(&n, &cert_of(0));
        keep_and_journal(&ledger, &n, 1..ANCHOR_JOURNAL_PER_NODE).await;
        ledger.keep_raw_for_test(&n, key_of(0), &cert_of(0), false);
        let fresh = cert_of(701);
        ledger.keep_raw_for_test(&n, key_of(701), &fresh, true);
        ledger.journal_anchor(&n, &fresh);
        assert_eq!(ledger.anchor_journal_refused.load(Ordering::Relaxed), 0, "a dead append in flight is room to come, not a refusal");
        ledger.release_held_for_test();
        let first = [(n.clone(), digest(&cert_of(0)))];
        until_true("the held append settled", || ledger.anchor_journaled_for_test(&n, &cert_of(0))).await;
        assert!(ledger.anchors_durable_for(&first).await, "the held append is on disk");
        ledger.journal_anchor(&n, &fresh);
        until_true("the compaction removed the dead record", || ledger.compaction.removed.load(Ordering::Relaxed) == 1).await;
        ledger.journal_anchor(&n, &fresh);
        assert!(ledger.anchors_durable_for(&ledger.kept_certs()).await, "every kept certificate is journaled");
        assert_eq!(ledger.anchor_journal_refused.load(Ordering::Relaxed), 0, "nothing was refused");
    }

    /// **#987's review, S1: the refusal reads the budget afresh.** N's first certificate is held in flight and then
    /// dropped, 31 more are journaled, and a new one is offered: the first reads see the budget full and nothing dead
    /// journaled. Between them and the refusal the held append settles (the plant does what its settle does), so the
    /// dropped certificate is journaled and dead, and N's kept certificates journaled or in flight are 31 of 32. Nothing
    /// is refused. Seen failing first with the refusal decided on the first reads (and the in-flight check read after
    /// the plant): refused 1.
    #[tokio::test]
    async fn an_append_settling_between_the_budget_reads_refuses_nothing() {
        let ledger = IdentityLedger::default();
        ledger.open_journal(&temp_journal("budget-reads")).unwrap();
        let n: NodeId = "127.0.0.1:9110".parse().unwrap();
        ledger.hook_appends_for_test(Some(ledger.anchor_mark()), None);
        ledger.keep_raw_for_test(&n, key_of(0), &cert_of(0), true);
        ledger.journal_anchor(&n, &cert_of(0));
        keep_and_journal(&ledger, &n, 1..ANCHOR_JOURNAL_PER_NODE).await;
        ledger.keep_raw_for_test(&n, key_of(0), &cert_of(0), false);
        let (tally, node, first) = (Arc::clone(&ledger.anchor_tally), n.clone(), digest(&cert_of(0)));
        ledger.anchor_tally.between_budget_reads.store(Some(Arc::new(Box::new(move || {
            // What `SettleAppend::finish(true)` does for the held append.
            if set_edit(&tally.journaled, &node, first, true) {
                tally.journaled_total.fetch_add(1, Ordering::Relaxed);
            }
            set_edit(&tally.inflight, &node, first, false);
        }))));
        let fresh = cert_of(702);
        ledger.keep_raw_for_test(&n, key_of(702), &fresh, true);
        ledger.journal_anchor(&n, &fresh);
        ledger.anchor_tally.between_budget_reads.store(None);
        assert_eq!(ledger.anchor_journal_refused.load(Ordering::Relaxed), 0, "31 kept and held of 32: room to come, not a refusal");
        ledger.release_held_for_test();
    }

    /// **The bound under "refuse nothing while a dropped anchor's append is in flight"** (#926's split). A peer rotates
    /// four hundred times while the node keeps its sixteen newest: in the first two hundred no append settles (the test's
    /// thread never yields to them — a disk that has stopped), so every offer past the budget meets the early return; in
    /// the next two hundred the appends and compactions run between rotations. Throughout, the node never has more than
    /// [`ANCHOR_JOURNAL_PER_NODE`] of the peer's certificates journaled and in flight together, and nothing is refused.
    /// The early return appends and keeps nothing: what a peer can make the node journal is bounded by the budget check
    /// before it, which counts appends in flight — at most the budget, plus one per fold running concurrently (the check
    /// and the insert are not one step, which predates the early return); what it keeps, by the fold's caps
    /// ([`MAX_CERTS_PER_NODE`] anchors of [`KEPT_CERTS_PER_ANCHOR`] certificates, 32), which this test, keeping raw
    /// certificates, does not exercise. Seen failing with the budget check taken out (`node_full` never true): 33 held at
    /// rotation 32; and with the refusal decided without the fresh count, the budget refused.
    #[tokio::test]
    async fn a_peer_rotating_past_a_held_append_never_holds_more_than_the_budget() {
        let ledger = IdentityLedger::default();
        ledger.open_journal(&temp_journal("inflight-bound")).unwrap();
        let n: NodeId = "127.0.0.1:9109".parse().unwrap();
        ledger.hook_appends_for_test(Some(ledger.anchor_mark()), None);
        let mut most = 0;
        for i in 0..400 {
            ledger.keep_raw_for_test(&n, key_of(i), &cert_of(i), true);
            if i >= MAX_CERTS_PER_NODE {
                ledger.keep_raw_for_test(&n, key_of(i - MAX_CERTS_PER_NODE), &cert_of(i - MAX_CERTS_PER_NODE), false);
            }
            ledger.journal_anchor(&n, &cert_of(i));
            if i == 200 {
                ledger.release_held_for_test();
            }
            if i >= 200 {
                for _ in 0..4 {
                    tokio::task::yield_now().await;
                }
            }
            let held = ledger.anchors_journaled_count_for_test(&n) + ledger.anchors_inflight_count_for_test(&n);
            most = most.max(held);
            assert!(held <= ANCHOR_JOURNAL_PER_NODE, "rotation {i}: {held} journaled and in flight");
            assert_eq!(ledger.anchor_journal_refused.load(Ordering::Relaxed), 0, "rotation {i}: nothing refused");
        }
        assert_eq!(most, ANCHOR_JOURNAL_PER_NODE, "the rotations filled the budget, so the bound was exercised");
    }

    /// **The decision of 2026-11-17: the budget counts the anchors a node keeps now, not every one it ever kept.** A
    /// node's 32 kept certificates are journaled beside a counted revocation; it stops keeping five of them and keeps a
    /// new one. The new one meets a full budget, the journal is compacted — the five dropped anchors' records leave it
    /// — and the next offer journals it: every kept certificate is durable again, nothing was refused, and a restart
    /// over the compacted journal reads back exactly the kept anchors and the counted revocation. Seen failing first
    /// with the budget refusing whenever the journal is full (no compaction): the new certificate was refused and
    /// `anchors_durable_for(kept_certs())` answered `false`.
    #[tokio::test]
    async fn the_anchor_budget_counts_the_anchors_kept_now() {
        let path = temp_journal("compact");
        let ledger = IdentityLedger::default();
        ledger.open_journal(&path).unwrap();
        let n: NodeId = "127.0.0.1:9103".parse().unwrap();
        let counted_record = super::super::revocation_tests::record(&n, 1, RevocationKind::Stolen, 5);
        assert!(ledger.record_counted(&n, &candidate(&n, &counted_record.path(), &counted_record.encode()).unwrap()));
        keep_and_journal(&ledger, &n, 0..ANCHOR_JOURNAL_PER_NODE).await;
        for i in 0..5 {
            ledger.keep_raw_for_test(&n, key_of(i), &cert_of(i), false);
        }
        let fresh = cert_of(700);
        ledger.keep_raw_for_test(&n, key_of(700), &fresh, true);
        ledger.journal_anchor(&n, &fresh);
        until_true("the compaction removed the five dead records", || ledger.compaction.removed.load(Ordering::Relaxed) == 5).await;
        assert_eq!(ledger.anchors_journaled_count_for_test(&n), ANCHOR_JOURNAL_PER_NODE - 5, "the dropped anchors stopped counting");
        ledger.journal_anchor(&n, &fresh);
        assert!(ledger.anchors_durable_for(&ledger.kept_certs()).await, "every kept certificate is journaled again");
        assert_eq!(ledger.anchor_journal_refused.load(Ordering::Relaxed), 0, "nothing was refused");
        ledger.close_journal();
        tokio::time::sleep(std::time::Duration::from_millis(50)).await;

        let records = super::super::journal::read_journal(&path).unwrap();
        let (mut anchors, mut counted) = (HashSet::new(), 0);
        for r in &records {
            match mycelium_core::serde_fixint::from_slice::<JournalEntry>(r).unwrap() {
                JournalEntry::Anchor { der, .. } => assert!(anchors.insert(der), "one record per kept certificate"),
                JournalEntry::Counted { bytes, .. } => {
                    assert_eq!(bytes, counted_record.encode());
                    counted += 1;
                }
                JournalEntry::Saturated { .. } | JournalEntry::EndedByCa { .. } | JournalEntry::Standing { .. } => panic!("no node saturated, and no word of the CA's or an authority's"),
            }
        }
        let want: HashSet<Vec<u8>> = (5..ANCHOR_JOURNAL_PER_NODE).map(|i| cert_of(i).to_vec()).chain([fresh.to_vec()]).collect();
        assert_eq!(anchors, want, "exactly the anchors kept");
        assert_eq!(counted, 1, "the counted revocation is untouched");
    }

    /// Four kept anchors and a counted revocation journaled at `path`, two of the anchors then dropped: the state both
    /// crash windows start from. Returns the ledger and the node.
    async fn before_a_compaction(path: &std::path::Path, crash_at: u8) -> (IdentityLedger, NodeId) {
        let ledger = IdentityLedger::default();
        ledger.open_journal_crashing_for_test(path, crash_at).unwrap();
        let n: NodeId = "127.0.0.1:9104".parse().unwrap();
        let r = super::super::revocation_tests::record(&n, 1, RevocationKind::Stolen, 5);
        assert!(ledger.record_counted(&n, &candidate(&n, &r.path(), &r.encode()).unwrap()));
        keep_and_journal(&ledger, &n, 0..4).await;
        until_true("the counted record is on disk", || super::super::journal::read_journal(path).unwrap().len() == 5).await;
        for i in 0..2 {
            ledger.keep_raw_for_test(&n, key_of(i), &cert_of(i), false);
        }
        (ledger, n)
    }

    fn anchor_ders(path: &std::path::Path) -> Vec<Vec<u8>> {
        super::super::journal::read_journal(path).unwrap().iter().filter_map(|r| match mycelium_core::serde_fixint::from_slice::<JournalEntry>(r) {
            Ok(JournalEntry::Anchor { der, .. }) => Some(der),
            _ => None,
        }).collect()
    }

    fn compact_tmp(path: &std::path::Path) -> std::path::PathBuf {
        std::path::PathBuf::from(format!("{}.compact", path.display()))
    }

    /// **The compaction's first crash window: a crash before the rename.** The live set is written and synced under the
    /// temporary name and the process stops. The journal is byte for byte what it was — every anchor record, dropped
    /// or kept, and the counted revocation — the compaction is counted as failed, and the next open removes the
    /// temporary and reads the whole old journal. Seen failing first with the live set written over the journal's own
    /// name (no temporary, no rename): the dropped anchors' records were already gone at the crash.
    #[tokio::test]
    async fn a_crash_before_the_compactions_rename_leaves_the_journal_as_it_was() {
        let path = temp_journal("crash-before");
        let (ledger, n) = before_a_compaction(&path, 1).await;
        let before = std::fs::read(&path).unwrap();
        assert_eq!(ledger.compact_anchor_journal().await, 0, "the compaction did not finish");
        assert_eq!(ledger.compaction.failed.load(Ordering::Relaxed), 1);
        assert_eq!(std::fs::read(&path).unwrap(), before, "the journal is untouched");
        assert!(compact_tmp(&path).exists(), "the temporary a crash leaves");
        ledger.close_journal();
        tokio::time::sleep(std::time::Duration::from_millis(50)).await;

        let again = IdentityLedger::default();
        again.open_journal(&path).unwrap();
        assert!(!compact_tmp(&path).exists(), "the next open removes the temporary");
        assert_eq!(std::fs::read(&path).unwrap(), before);
        assert_eq!(anchor_ders(&path).len(), 4, "every anchor record read back");
        assert_eq!(again.ended.of(&n).len(), 1, "and the counted revocation");
    }

    /// **A compaction that fails before its rename leaves the bookkeeping true.** The temporary's name is taken, so
    /// the rewrite changes nothing: the failure is counted, and the two dropped anchors' records — still on disk — are
    /// still counted as journaled, so the next compaction, once the name is free, removes them. Seen failing first
    /// without the records put back: the bookkeeping said two while the file held four, nothing was dead any more by
    /// its count, and the second compaction removed nothing.
    #[tokio::test]
    async fn a_compaction_that_changes_nothing_leaves_the_journaled_set_as_it_was() {
        let path = temp_journal("unchanged");
        let (ledger, n) = before_a_compaction(&path, 0).await;
        std::fs::create_dir(compact_tmp(&path)).unwrap();
        assert_eq!(ledger.compact_anchor_journal().await, 0);
        assert_eq!(ledger.compaction.failed.load(Ordering::Relaxed), 1);
        assert_eq!(anchor_ders(&path).len(), 4, "the journal is as it was");
        assert_eq!(ledger.anchors_journaled_count_for_test(&n), 4, "and so is what this node counts as journaled");
        std::fs::remove_dir(compact_tmp(&path)).unwrap();
        assert_eq!(ledger.compact_anchor_journal().await, 2, "the next compaction removes the two dropped anchors");
        assert_eq!(anchor_ders(&path).len(), 2);
        assert_eq!(ledger.anchors_journaled_count_for_test(&n), 2);
    }

    fn on_disk(path: &std::path::Path, der: &[u8]) -> bool {
        anchor_ders(path).iter().any(|r| r.as_slice() == der)
    }

    /// **#812's review F2: an append that settles after a compaction is not believed durable unless it is on disk.**
    /// K is kept and journaled, D is journaled and dropped (so the compaction has a record to remove). X is kept and
    /// its append acknowledged; before that append settles (held there), X stops being kept and the journal is compacted.
    /// X is in flight, so its frame is kept, and the settle that follows — putting X on the journaled set — is true. Kept
    /// again, X is durable and on disk. The durable claim is asserted before the count of removed records, so
    /// it is the claim that fails. Seen failing first with the compaction not consulting the in-flight set: X was on
    /// the journaled set and the journal did not hold it.
    #[tokio::test]
    async fn an_append_settling_after_a_compaction_is_on_disk_when_it_is_believed_durable() {
        let path = temp_journal("inflight-compact");
        let ledger = Arc::new(IdentityLedger::default());
        ledger.open_journal(&path).unwrap();
        let n: NodeId = "127.0.0.1:9105".parse().unwrap();
        keep_and_journal(&ledger, &n, 0..2).await; // K = 0, D = 1
        ledger.keep_raw_for_test(&n, key_of(1), &cert_of(1), false);
        let x = cert_of(2);
        ledger.keep_raw_for_test(&n, key_of(2), &x, true);
        let held = ledger.appends_started_for_test();
        ledger.anchor_tally.hold_settled_plus1.store(held + 1, Ordering::Release);
        ledger.journal_anchor(&n, &x);
        // On disk and not settled: what the rewrite finds.
        let deadline = std::time::Instant::now() + std::time::Duration::from_secs(10);
        while !on_disk(&path, &x) {
            assert!(std::time::Instant::now() < deadline, "X never reached the journal");
            tokio::time::sleep(std::time::Duration::from_millis(1)).await;
        }
        assert!(!ledger.anchor_journaled_for_test(&n, &x), "X settled before the compaction: nothing is tested");
        ledger.keep_raw_for_test(&n, key_of(2), &x, false);
        let removed = tokio::time::timeout(std::time::Duration::from_secs(10), ledger.compact_anchor_journal()).await.expect("bounded");
        // Let X settle: the append task may reach its gate after a release, so release until it is through.
        ledger.anchor_tally.hold_settled_plus1.store(0, Ordering::Release);
        while in_set(&ledger.anchor_tally.inflight, &n, &digest(&x)) {
            assert!(std::time::Instant::now() < deadline, "X never settled");
            ledger.release_held_for_test();
            tokio::time::sleep(std::time::Duration::from_millis(1)).await;
        }
        // The claim itself, first (#812's confirm round): believed durable only when the journal holds it.
        assert!(!ledger.anchor_journaled_for_test(&n, &x) || on_disk(&path, &x), "X is on the journaled set and the journal does not hold it");
        ledger.keep_raw_for_test(&n, key_of(2), &x, true);
        ledger.journal_anchor(&n, &x);
        let durable = tokio::time::timeout(std::time::Duration::from_secs(10), ledger.anchors_durable_for(&ledger.kept_certs())).await.expect("bounded");
        tokio::time::sleep(std::time::Duration::from_millis(100)).await;
        assert!(!durable || on_disk(&path, &x), "anchors_durable_for answered true for a kept certificate the journal does not hold");
        assert!(durable, "X kept again: durable");
        assert_eq!(removed, 1, "D's record, and only D's, left the journal");
        assert_eq!(ledger.dead_journaled(None), 0, "nothing is counted dead that no record stands for");
    }

    /// **#812's review F2, concurrently and with no plant (the confirm round's run, adopted): keeping, dropping and
    /// compacting at once never leaves the journaled set naming a record the journal does not hold.** On a
    /// multi-thread runtime one task keeps, offers and drops three certificates while another compacts; at each
    /// quiescent point the journaled set must be a subset of the file. 400 rounds, bounded at 40 s. It witnesses the
    /// in-flight rule; the second look's window is a few instructions wide and only the planted test above reaches
    /// it. Seen failing first with the compaction not consulting the in-flight set: a phantom within the first rounds.
    #[tokio::test(flavor = "multi_thread", worker_threads = 4)]
    async fn keeping_dropping_and_compacting_at_once_never_believes_what_is_not_on_disk() {
        let path = temp_journal("stress");
        let ledger = Arc::new(IdentityLedger::default());
        ledger.open_journal(&path).unwrap();
        let n: NodeId = "127.0.0.1:9110".parse().unwrap();
        keep_and_journal(&ledger, &n, 0..1).await; // K stays kept, so no dead record is retained as the peer's memory
        let started = std::time::Instant::now();
        let (mut rounds, mut removed_total) = (0u32, 0u64);
        while rounds < 400 && started.elapsed() < std::time::Duration::from_secs(40) {
            rounds += 1;
            let (l1, n1) = (Arc::clone(&ledger), n.clone());
            let toggler = tokio::spawn(async move {
                for i in 0..40usize {
                    let c = 2 + (i % 3);
                    l1.keep_raw_for_test(&n1, key_of(c), &cert_of(c), true);
                    l1.journal_anchor(&n1, &cert_of(c));
                    tokio::task::yield_now().await;
                    l1.keep_raw_for_test(&n1, key_of(c), &cert_of(c), false);
                    tokio::task::yield_now().await;
                }
            });
            let l2 = Arc::clone(&ledger);
            let compactor = tokio::spawn(async move {
                let mut removed = 0;
                for _ in 0..40 {
                    removed += l2.compact_anchor_journal().await;
                    tokio::task::yield_now().await;
                }
                removed
            });
            tokio::time::timeout(std::time::Duration::from_secs(20), toggler).await.expect("bounded").unwrap();
            removed_total += tokio::time::timeout(std::time::Duration::from_secs(20), compactor).await.expect("bounded").unwrap();
            // Quiesce: no append in flight for this peer (bounded).
            let all: Vec<(NodeId, [u8; 32])> = (0..6).map(|i| (n.clone(), digest(&cert_of(i)))).collect();
            tokio::time::timeout(std::time::Duration::from_secs(10), ledger.anchors_durable_for(&all)).await.expect("bounded");
            let believed: HashSet<[u8; 32]> = ledger.anchor_tally.journaled.pin().get(&n).cloned().unwrap_or_default();
            let disk: HashSet<[u8; 32]> = anchor_ders(&path).iter().map(|d| digest(d)).collect();
            let phantom = believed.difference(&disk).count();
            assert_eq!(phantom, 0, "round {rounds}: certificates on the journaled set that the journal does not hold (compactions removed {removed_total} so far)");
        }
        assert!(removed_total > 0, "the compaction never had work: the run witnessed nothing");
    }

    /// **#812's review F2, the narrower window: a certificate kept again while the compaction is deciding about it.**
    /// D is journaled and dropped. Between the compaction's first look at D's record and its taking D off the
    /// journaled set (a plant), the fold keeps D again and offers it to the journal, which appends nothing: D is on
    /// the journaled set. The compaction looks again, sees D kept, puts it back and keeps the frame — D is believed
    /// durable and the journal holds it. Seen failing first without the second look: D's frame was left out while D
    /// was kept.
    #[tokio::test]
    async fn a_certificate_kept_again_while_the_compaction_decides_keeps_its_record() {
        let path = temp_journal("relook");
        let ledger = Arc::new(IdentityLedger::default());
        ledger.open_journal(&path).unwrap();
        let n: NodeId = "127.0.0.1:9106".parse().unwrap();
        keep_and_journal(&ledger, &n, 0..2).await; // K = 0, D = 1
        let d = cert_of(1);
        ledger.keep_raw_for_test(&n, key_of(1), &d, false);
        let l2 = Arc::clone(&ledger);
        let plant: BetweenLooks = Box::new(move |node, der| {
            l2.keep_raw_for_test(node, key_of(1), der, true);
            l2.journal_anchor(node, der);
        });
        ledger.compaction.between_looks.store(Some(Arc::new(plant)));
        tokio::time::timeout(std::time::Duration::from_secs(10), ledger.compact_anchor_journal()).await.expect("bounded");
        ledger.compaction.between_looks.store(None);
        assert!(on_disk(&path, &d), "D is kept: its record stays");
        assert!(ledger.anchor_journaled_for_test(&n, &d));
        assert!(tokio::time::timeout(std::time::Duration::from_secs(10), ledger.anchors_durable_for(&ledger.kept_certs())).await.expect("bounded"));
    }

    /// **#812's review F7: a record this binary would not restore is not the compaction's to remove.** An `Anchor`
    /// whose certificate does not parse here — a newer binary's, read after a downgrade — is kept through a compaction
    /// that removes a dead record beside it. Seen failing first with such a record judged like any other: it was not
    /// kept, so it was removed.
    #[tokio::test]
    async fn a_compaction_keeps_an_anchor_record_this_binary_would_not_restore() {
        let path = temp_journal("unrestorable");
        let ledger = IdentityLedger::default();
        ledger.open_journal(&path).unwrap();
        let n: NodeId = "127.0.0.1:9107".parse().unwrap();
        let foreign = b"a newer binary's certificate".to_vec();
        let entry = JournalEntry::Anchor { node: n.to_string(), der: foreign.clone() };
        ledger.journal.load_full().unwrap().append(mycelium_core::serde_fixint::to_vec(&entry).unwrap()).await.unwrap();
        keep_and_journal(&ledger, &n, 0..2).await;
        ledger.keep_raw_for_test(&n, key_of(1), &cert_of(1), false);
        assert_eq!(tokio::time::timeout(std::time::Duration::from_secs(10), ledger.compact_anchor_journal()).await.expect("bounded"), 1);
        assert!(on_disk(&path, &foreign), "kept as it is");
        assert!(!on_disk(&path, &cert_of(1)), "the dead record beside it went");
    }

    /// **#812's review F1, at the journal: the last record of a peer this node keeps nothing of stays.** Three anchors
    /// of a peer are journaled and all three dropped: nothing is removable by the node's own count, and a compaction
    /// asked for all the same keeps one — the memory a restart rebuilds the peer's entry from. Once a certificate of
    /// the peer is kept and journaled again, the dead records go. Seen failing first with every dead record
    /// removable: the journal held no record of the peer.
    #[tokio::test]
    async fn a_compaction_keeps_the_last_record_of_a_peer_with_nothing_kept() {
        let path = temp_journal("last-record");
        let ledger = IdentityLedger::default();
        ledger.open_journal(&path).unwrap();
        let (n, other): (NodeId, NodeId) = ("127.0.0.1:9108".parse().unwrap(), "127.0.0.1:9109".parse().unwrap());
        keep_and_journal(&ledger, &n, 0..3).await;
        // Another peer with a dead record, so the compaction has work whatever it decides about N.
        keep_and_journal(&ledger, &other, 10..12).await;
        ledger.keep_raw_for_test(&other, key_of(11), &cert_of(11), false);
        for i in 0..3 {
            ledger.keep_raw_for_test(&n, key_of(i), &cert_of(i), false);
        }
        assert_eq!(ledger.dead_journaled(Some(&n)), 2, "one of N's three dead records is its memory");
        assert_eq!(tokio::time::timeout(std::time::Duration::from_secs(10), ledger.compact_anchor_journal()).await.expect("bounded"), 3);
        let of_n = |path: &std::path::Path| (0..3).filter(|i| on_disk(path, &cert_of(*i))).count();
        assert_eq!(of_n(&path), 1, "exactly one record of N is left");
        assert_eq!(ledger.anchors_journaled_count_for_test(&n), 1, "and it is still counted as journaled");
        keep_and_journal(&ledger, &n, 5..6).await;
        assert_eq!(tokio::time::timeout(std::time::Duration::from_secs(10), ledger.compact_anchor_journal()).await.expect("bounded"), 1);
        assert_eq!(of_n(&path), 0, "N is anchored on disk again: its dead record goes");
        assert!(on_disk(&path, &cert_of(5)));
    }

    /// **The compaction's second crash window: a crash after the rename**, before the directory is synced and the
    /// writer has reopened the file. The journal under its name is the compacted one, whole: the two kept anchors and
    /// the counted revocation, no temporary beside it; a restart reads exactly those. The stopped writer refuses the
    /// next append rather than write to the replaced file. Seen failing first with the writer left unpoisoned after
    /// the stop: the append was acknowledged, and absent from the journal at the restart.
    #[tokio::test]
    async fn a_crash_after_the_compactions_rename_leaves_the_compacted_journal_whole() {
        let path = temp_journal("crash-after");
        let (ledger, n) = before_a_compaction(&path, 2).await;
        assert_eq!(ledger.compact_anchor_journal().await, 0, "the compaction reported no success");
        assert!(!compact_tmp(&path).exists(), "renamed");
        let want: Vec<Vec<u8>> = (2..4).map(|i| cert_of(i).to_vec()).collect();
        assert_eq!(anchor_ders(&path), want, "the compacted journal, whole");
        // The writer still holds the replaced file: an append now must not be acknowledged.
        let late = cert_of(800);
        ledger.keep_raw_for_test(&n, key_of(800), &late, true);
        ledger.journal_anchor(&n, &late);
        assert!(!ledger.anchors_durable_for(&[(n.clone(), digest(&late))]).await, "an append after the stop is refused, not lost silently");
        ledger.close_journal();
        tokio::time::sleep(std::time::Duration::from_millis(50)).await;

        let again = IdentityLedger::default();
        again.open_journal(&path).unwrap();
        assert_eq!(anchor_ders(&path), want);
        assert_eq!(again.ended.of(&n).len(), 1, "and the counted revocation");
    }
}
