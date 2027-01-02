//! A door's own record of the grants it admitted — the use marker a member cannot re-arm (critique plan row CR2,
//! first PR; the owner-signed rule, `docs/wiki/dev/owner-signed-records.md`).
//!
//! A grant admits one call at each enforcement point. The use is kept in three places, read in this order:
//!
//! 1. **This node's journal** ([`GrantUseLedger`], stream `grant/uses`, never gossiped). A use is appended and
//!    fsynced before the call is admitted; a restart folds it back; a member's KV write cannot touch it. A use the
//!    journal holds and does not show released reads **used**, whatever the KV says.
//! 2. **The marker key** `grant/{holder}/{term}/used/{point}` in the gossip KV — one key for every door of a class
//!    (`{point}` is `gateway` or `provider`, not a node), so it is how a door learns of a use at *another* door.
//!    Any member can write or tombstone it, so **anything other than *never written* reads used**: a verified
//!    marker, a value that does not verify, a tombstone, a release made elsewhere. Each odd reading is counted.
//! 3. The execution authority's in-memory claim (`claim_grant_use`), where two concurrent presentations at this
//!    node meet.
//!
//! **A release is honoured only by the door that made it** (decided 2026-11-13). A door that claimed a use and then
//! knows nothing ran writes a signed release over its own marker and then appends the release to its journal. At that door
//! the key then reads unused when it holds exactly that release — this node's, signed, naming the use the journal
//! shows released — or was never written. At every other door a release is a value like any other and reads used:
//! a reader that did not record the use cannot tell a genuine release of the newest use from a replayed older one,
//! from a member's own marker-and-release pair written over another door's use, or from a release that overlapped
//! another door's admission. The signed release in the KV is therefore **never the reason** a grant reads unused —
//! the journal is; the KV copy says to the other doors and to an auditor who released what, and is what a collector
//! reads.
//!
//! Nothing in Layer I learns of `grant/`: the store applies a forged marker, a garbage value and a tombstone as it
//! applies anything. The reading is made here, at the door.
//!
//! **Not built, stated** (`docs/features/grants.md`): two doors' concurrent admission of one grant; a door that
//! never recorded the use reads *never written* once a planted tombstone is collected; a member can spend a grant
//! by writing the key first; the journal is not compacted.

use super::journal::Journal;
use super::TaskCtx;
use crate::node_id::NodeId;
use mycelium_core::sig;
use serde::{Deserialize, Serialize};
use std::collections::HashMap;
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::{Arc, Mutex};

/// The journal's stream identity (one per destination: a replay of another journal cannot answer for this one).
const STREAM: &str = "grant/uses";
/// How long this door remembers a use: a grant's window is at most `GRANT_TTL_CAP_SECS`, so a grant that was
/// current when it was used has expired once this has passed.
const RETENTION_MS: u64 = crate::mandate::grant::GRANT_TTL_CAP_SECS * 1_000 + 120_000;

/// The stable name of the refusal a door answers when its own marker write lost to a newer value at the key.
pub(crate) const GRANT_USE_SUPERSEDED: &str = "grant_use_superseded";
/// The stable name of the refusal a door answers when its store applied nothing of its marker write (the live-entry
/// cap, `max_store_entries`): the key holds no marker here, the call does not run, and the use stands in the journal.
pub(crate) const GRANT_USE_NOT_STORED: &str = "grant_use_not_stored";

/// What a door's marker write established, read from its receipt. Only [`MarkerWrite::Current`] admits the call.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum MarkerWrite {
    /// The marker is the key's value (`Applied`, or `AlreadyCurrent`).
    Current,
    /// A newer value held the key and LWW kept it (`Superseded`) — or an outcome this code does not know, which is
    /// not *current* either. The use stands in this door's journal: something is at the key that it did not read.
    Superseded,
    /// The store refused the write and applied nothing (`Refused`: the live-entry cap). No marker is at the key
    /// here for a reader to find, so the call does not run. The use stands in the journal, as for `Superseded`: the
    /// write path syncs the record to the WAL and gossips it whatever the local apply did, so the marker may be on
    /// this node's disk (a restart replays it) and at its peers — a give-back here would disagree with both.
    NotStored,
}

/// What a use record says: a use, or the release of one.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub(crate) enum UseKind {
    Use,
    Release,
}

/// The value at a marker key: a door's signed statement that it admitted a call under a grant (`use`), or
/// that the use it names ran nothing (`release`). JSON, as the other `grant/` records are. The body names the grant
/// (its holder segment and term — the key's), the door (the key's `{point}`), the door's node and the use.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub(crate) struct UseRecord {
    pub(crate) kind: UseKind,
    /// `{holder segment}/{term}` — the grant, as the key names it.
    pub(crate) grant: String,
    /// The enforcement point's tag, as the key names it (`gateway`, `provider`).
    pub(crate) door: String,
    /// The node whose door this was.
    pub(crate) node: String,
    /// The use: unique per admission at that node. A release names the use it releases.
    #[serde(rename = "use")]
    pub(crate) use_id: String,
    pub(crate) at_ms: u64,
    /// The end of the grant's own window, as the door that admitted the call read it (identity-and-lifecycle I4;
    /// #794's round-3 review, D3). Signed with the rest: the door's collector keeps its marker at least
    /// this long from its own signed body, with no need of its ledger or journal.
    pub(crate) until_ms: u64,
    /// The door's node's signature over [`UseRecord::payload`], as `grant/use` in its fleet, in the form a record carries it
    /// (`sig::Signature`). Absent on a node with no identity, which signs nothing anywhere.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub(crate) sig: Option<String>,
}

impl UseRecord {
    /// What the signature covers: one byte, `1` for a use and `2` for a release; the grant, the door, the node and the use,
    /// each a little-endian `u32` length and its bytes; `at_ms` and `until_ms`, little-endian.
    pub(crate) fn payload(&self) -> Vec<u8> {
        let mut out = vec![match self.kind {
            UseKind::Use => 1,
            UseKind::Release => 2,
        }];
        for field in [&self.grant, &self.door, &self.node, &self.use_id] {
            super::gateway_caller::put_field(&mut out, field.as_bytes());
        }
        out.extend_from_slice(&self.at_ms.to_le_bytes());
        out.extend_from_slice(&self.until_ms.to_le_bytes());
        out
    }

    /// A record of `kind` for the use `use_id` at this node's door, signed with the node's key when it has one.
    pub(crate) fn signed(ctx: &TaskCtx, kind: UseKind, marker_key: &str, use_id: &str, until_ms: u64) -> Option<Self> {
        let (grant, door) = split_marker_key(marker_key)?;
        let mut r = Self {
            kind,
            grant: grant.to_string(),
            door: door.to_string(),
            node: ctx.node_id.to_string(),
            use_id: use_id.to_string(),
            at_ms: ctx.hlc.moment().wall_ms,
            until_ms,
            sig: None,
        };
        r.sig = super::gateway_caller::sign_as(ctx, &sig::domain::GRANT_USE, &r.payload());
        Some(r)
    }

    /// Signed again with `key` as a record of `fleet` (tests).
    #[cfg(all(test, feature = "compliance"))]
    pub(crate) fn sign_with(&mut self, key: &ed25519_dalek::SigningKey, fleet: sig::FleetId) {
        self.sig = Some(sig::sign(&sig::domain::GRANT_USE, fleet, &sig::SecretKey::ed25519(key), &self.payload()).unwrap().to_base64());
    }

    pub(crate) fn to_bytes(&self) -> Vec<u8> {
        serde_json::to_vec(self).unwrap_or_default()
    }

    /// Does this record name the grant and the door `marker_key` names, under a signature by a key this node trusts
    /// for the node the body names (this node's own retired keys included, for its own)? A node with no identity trusts no signature and signs none: there, its **own**
    /// unsigned record passes, and nothing else does.
    fn verifies_at(&self, ctx: &TaskCtx, marker_key: &str) -> bool {
        if split_marker_key(marker_key) != Some((self.grant.as_str(), self.door.as_str())) {
            return false;
        }
        let Ok(node) = self.node.parse::<NodeId>() else { return false };
        if ctx.tls.get().is_none() {
            return node == ctx.node_id && self.sig.is_none();
        }
        self.sig.as_deref().is_some_and(|carried| super::gateway_caller::signed_by_node_once(ctx, &sig::domain::GRANT_USE, &node, &self.payload(), carried, self.at_ms))
    }
}

/// **This node's own use marker or release at `marker_key`** (identity-and-lifecycle I4's collector: a door collects
/// only what it signed): the record's `at_ms` when it parses, names the key's grant and door, names this node and
/// verifies under this node's key; `None` for anything else — another door's record, a forged one.
pub(crate) fn own_record_at(ctx: &TaskCtx, marker_key: &str, bytes: &[u8]) -> Option<(u64, u64)> {
    let r: UseRecord = serde_json::from_slice(bytes).ok()?;
    (r.node.parse::<NodeId>().ok()? == ctx.node_id && r.verifies_at(ctx, marker_key)).then_some((r.at_ms, r.until_ms))
}

/// `grant/{holder}/{term}/used/{point}` → (`{holder}/{term}`, `{point}`).
fn split_marker_key(key: &str) -> Option<(&str, &str)> {
    let rest = key.strip_prefix("grant/")?;
    let (grant, door) = rest.rsplit_once("/used/")?;
    (!grant.is_empty() && !door.is_empty() && !door.contains('/')).then_some((grant, door))
}

/// Is `u` still held at `now_ms`? Past the retention after it, **and** past its grant's own window: a grant can be
/// longer than the retention (`GrantVerifier` caps no `grant:` window), and a use forgotten inside the window could
/// be made again (#794's round-2 review, C2).
fn held(u: &OwnUse, now_ms: u64) -> bool {
    u.at_ms.saturating_add(RETENTION_MS).max(u.until_ms.saturating_add(120_000)) > now_ms
}

/// One use this door made of a grant, as its journal holds it.
#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) struct OwnUse {
    pub(crate) use_id: String,
    pub(crate) released: bool,
    pub(crate) at_ms: u64,
    /// The end of the grant's own window (identity-and-lifecycle I4; #794's round-2 review, C2): the use is kept —
    /// in memory, and its marker in the KV — at least until then.
    pub(crate) until_ms: u64,
}

#[derive(Serialize, Deserialize)]
#[serde(tag = "e", rename_all = "lowercase")]
enum Entry {
    Used { key: String, #[serde(rename = "use")] use_id: String, at_ms: u64, until_ms: u64 },
    Released { key: String, #[serde(rename = "use")] use_id: String, at_ms: u64 },
    /// A deletion was seen at each of these grants' revocation keys (#1167).
    Ended { keys: Vec<String>, until_ms: u64 },
}

/// Why a read at a marker key found the grant used, or odd. Each is a counter on `GET /stats` (`grant_use`) and a
/// label of `mycelium_grant_use_reads_total{reading}`.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum Odd {
    /// A tombstone at the key: read as used.
    Tombstone,
    /// A value that is no use record, or a marker that does not verify: read as used.
    Unverifiable,
    /// A verified release made by another node's door: read as used here.
    ReleaseElsewhere,
    /// A release that does not verify — signed by a key the reader does not trust for the node it names, or naming
    /// another grant or door: read as used.
    ReleaseForged,
    /// A genuine release by this node that is not the release of the use its journal shows released — an earlier
    /// release written back over a later use: read as used.
    ReleaseReplayed,
    /// This door's own marker or release write lost to a newer value at the key — or its release was not written
    /// because the key no longer held this door's marker for that use.
    Superseded,
    /// This door's own marker write was refused by the store (the live-entry cap): nothing applied, the call
    /// refused, the use standing at this door.
    NotStored,
}

impl Odd {
    pub(crate) const ALL: [Odd; 7] = [Odd::Tombstone, Odd::Unverifiable, Odd::ReleaseElsewhere, Odd::ReleaseForged, Odd::ReleaseReplayed, Odd::Superseded, Odd::NotStored];

    pub(crate) fn label(self) -> &'static str {
        match self {
            Odd::Tombstone => "tombstone",
            Odd::Unverifiable => "unverifiable",
            Odd::ReleaseElsewhere => "release_elsewhere",
            Odd::ReleaseForged => "release_forged",
            Odd::ReleaseReplayed => "release_replayed",
            Odd::Superseded => "superseded",
            Odd::NotStored => "not_stored",
        }
    }
}

/// How many endings are remembered at once: any member can delete at a key.
const ENDED_AT_MOST: usize = 65_536;

/// This node's record of the grant uses its doors made: the journal, and its fold in memory.
#[derive(Default)]
pub(crate) struct GrantUseLedger {
    journal: arc_swap::ArcSwapOption<Journal>,
    /// Lock-order row 79: the newest use this node made at each marker key, from the journal. Leaf; never held
    /// across an `await` (the journal append is awaited with it released).
    uses: Mutex<HashMap<String, OwnUse>>,
    /// The map's size after its last prune, doubled: the next size at which it is pruned.
    prune_at: AtomicU64,
    odd: [AtomicU64; 7],
    /// The revocation keys at which this node saw a deletion, each with the end of what it says ([`remember_ended`](Self::remember_ended)).
    /// Lock-free, no lock row. Its one writer is the task that remembers.
    ended: papaya::HashMap<String, u64>,
    /// Endings that found no room.
    pub(crate) ended_refused: AtomicU64,
    /// Journal entries that did not decode at open; skipped.
    pub(crate) undecoded: AtomicU64,
    /// Test seam: run once between a use's journal append and its marker write — where another member's write to
    /// the key can land after the door's read.
    #[cfg(test)]
    pub(crate) before_marker_write: Mutex<Option<Box<dyn FnOnce() + Send>>>,
}

impl std::fmt::Debug for GrantUseLedger {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("GrantUseLedger").finish_non_exhaustive()
    }
}

impl GrantUseLedger {
    /// Fold the journal at `path` and open it for appends. Run once at start, before any door admits a call. Uses
    /// older than the retention are not kept in memory: their grants have expired.
    pub(crate) fn open_journal(&self, path: &std::path::Path, now_ms: u64) -> std::io::Result<()> {
        let existing = if path.exists() { super::journal::read_journal(path)? } else { Vec::new() };
        {
            let mut uses = self.uses.lock().unwrap_or_else(|e| e.into_inner());
            for bytes in existing {
                match super::grant_journals::decode::<Entry>(&bytes) {
                    Some(Entry::Used { key, use_id, at_ms, until_ms }) => {
                        uses.insert(key, OwnUse { use_id, released: false, at_ms, until_ms });
                    }
                    Some(Entry::Released { key, use_id, .. }) => {
                        if let Some(u) = uses.get_mut(&key).filter(|u| u.use_id == use_id) {
                            u.released = true;
                        }
                    }
                    Some(Entry::Ended { keys, until_ms }) => {
                        if until_ms > now_ms {
                            let ended = self.ended.pin();
                            keys.into_iter().for_each(|k| { ended.insert(k, until_ms); });
                        }
                    }
                    None => {
                        self.undecoded.fetch_add(1, Ordering::Relaxed);
                        tracing::warn!(journal = %path.display(), "grant-use journal: an entry did not decode; skipped");
                    }
                }
            }
            uses.retain(|_, u| held(u, now_ms));
        }
        self.journal.store(Some(Journal::open(path, STREAM)?));
        Ok(())
    }

    /// The journal, while it is open.
    #[cfg(feature = "compliance")]
    pub(crate) fn journal(&self) -> Option<Arc<Journal>> {
        self.journal.load_full()
    }

    /// Release the journal (shutdown, or a refused start): its ownership lock goes with the last handle — returned, so
    /// a caller can wait for an append still holding one to finish (#1069).
    pub(crate) fn close_journal(&self) -> Option<Arc<Journal>> {
        self.journal.swap(None)
    }

    /// The newest use this node made at `key`, if it still remembers one.
    pub(crate) fn own(&self, key: &str) -> Option<OwnUse> {
        self.uses.lock().unwrap_or_else(|e| e.into_inner()).get(key).cloned()
    }

    async fn append(&self, entry: &Entry) -> Result<(), String> {
        let Some(j) = self.journal.load_full() else { return Ok(()) };
        let bytes = super::grant_journals::encode(entry)?;
        j.append(bytes).await.map(|_| ()).map_err(|e| e.to_string())
    }

    /// Record that this node's door admits a call at `key` as use `use_id`: **on disk, fsynced, before this
    /// returns** on a node that persists, then in memory. `Err` names why it is not on disk; nothing is remembered
    /// then, and the caller refuses the call. A node with no `[persistence]` has no journal: the use is in memory,
    /// as everything there is.
    pub(crate) async fn record_use(&self, key: &str, use_id: &str, now: impl Into<crate::mandate::Moment>, until_ms: u64) -> Result<(), String> {
        let now = now.into();
        let at_ms = now.wall_ms;
        self.append(&Entry::Used { key: key.to_string(), use_id: use_id.to_string(), at_ms, until_ms }).await?;
        let mut uses = self.uses.lock().unwrap_or_else(|e| e.into_inner());
        if uses.len() as u64 >= self.prune_at.load(Ordering::Relaxed) {
            uses.retain(|_, u| held(u, now.forget_ms));
            self.prune_at.store((uses.len() as u64).saturating_mul(2).max(1_024), Ordering::Relaxed);
        }
        uses.insert(key.to_string(), OwnUse { use_id: use_id.to_string(), released: false, at_ms, until_ms });
        Ok(())
    }

    /// **Remember that the grants whose revocation keys are `keys` have ended** (#1167): a deletion was seen at each, which the store drops
    /// after a while. Until `until_ms`, by when any of them has ended by itself. In memory at once, then in the journal, as one entry.
    ///
    /// At most [`ENDED_AT_MOST`] at a time, those past their end making room first; what finds none is counted (`ended_refused`), and for it
    /// the store's own entry is all there is.
    pub(crate) async fn remember_ended(&self, mut keys: Vec<String>, now: impl Into<crate::mandate::Moment>, until_ms: u64) -> Result<(), String> {
        let now = now.into();
        {
            let ended = self.ended.pin();
            keys.retain(|k| !ended.contains_key(k));
            if ended.len() + keys.len() > ENDED_AT_MOST {
                // Not `retain`, which on papaya 0.1 hands its closure bytes beside the entry after a resize (`call_issuer::collect`).
                let over: Vec<String> = ended.iter().filter(|(_, until)| now.may_forget(**until)).map(|(k, _)| k.clone()).collect();
                over.iter().for_each(|k| { ended.remove(k); });
            }
            let refused = keys.split_off(ENDED_AT_MOST.saturating_sub(ended.len()).min(keys.len())).len();
            self.ended_refused.fetch_add(refused as u64, Ordering::Relaxed);
            keys.iter().for_each(|k| { ended.insert(k.clone(), until_ms); });
        }
        if keys.is_empty() { Ok(()) } else { self.append(&Entry::Ended { keys, until_ms }).await }
    }

    /// Whether [`remember_ended`](Self::remember_ended) was told of `key`.
    pub(crate) fn remembers_ended(&self, key: &str) -> bool {
        self.ended.pin().contains_key(key)
    }

    /// How many endings are remembered (`/stats`).
    pub(crate) fn ended_len(&self) -> usize {
        self.ended.len()
    }

    /// Record that the use `use_id` at `key` ran nothing: on disk first, then in memory. `Err` (the journal did not
    /// take it) leaves the use standing — the safe side.
    pub(crate) async fn record_release(&self, key: &str, use_id: &str, at_ms: u64) -> Result<(), String> {
        self.append(&Entry::Released { key: key.to_string(), use_id: use_id.to_string(), at_ms }).await?;
        if let Some(u) = self.uses.lock().unwrap_or_else(|e| e.into_inner()).get_mut(key).filter(|u| u.use_id == use_id) {
            u.released = true;
        }
        Ok(())
    }

    pub(crate) fn count(&self, odd: Odd) {
        self.odd[Odd::ALL.iter().position(|o| *o == odd).unwrap_or(0)].fetch_add(1, Ordering::Relaxed);
        #[cfg(feature = "metrics")]
        metrics::counter!("mycelium_grant_use_reads_total", "reading" => odd.label()).increment(1);
    }

    /// How many reads or writes met `odd` since this process started.
    pub(crate) fn counted(&self, odd: Odd) -> u64 {
        self.odd[Odd::ALL.iter().position(|o| *o == odd).unwrap_or(0)].load(Ordering::Relaxed)
    }
}

/// **Is the grant at `marker_key` used, as this node's door reads it?** The journal first; then the key, where
/// anything other than *never written* reads used — except this node's own signed release of the use its journal
/// shows released. Odd readings are counted on `ctx.grant_uses`.
pub(crate) fn reads_used(ctx: &TaskCtx, marker_key: &str) -> bool {
    let ledger = &ctx.grant_uses;
    let own = ledger.own(marker_key);
    if own.as_ref().is_some_and(|u| !u.released) {
        return true;
    }
    // The store's entry, not `kv_get`: a tombstone is an entry with no data, and it is not *never written*.
    let held: Option<Option<bytes::Bytes>> = ctx.kv_state.store.pin().get(marker_key).map(|e| e.data.clone());
    let odd = match held {
        None => return false,
        Some(None) => Odd::Tombstone,
        Some(Some(bytes)) => match serde_json::from_slice::<UseRecord>(&bytes) {
            Err(_) => Odd::Unverifiable,
            Ok(rec) => {
                let verified = rec.verifies_at(ctx, marker_key);
                match rec.kind {
                    // A verified marker is the ordinary reading of a grant used at another door, or at this one
                    // before its journal's retention: used, and nothing to count.
                    UseKind::Use if verified => return true,
                    UseKind::Use => Odd::Unverifiable,
                    UseKind::Release if !verified => Odd::ReleaseForged,
                    UseKind::Release if rec.node != ctx.node_id.to_string() => Odd::ReleaseElsewhere,
                    UseKind::Release => {
                        if own.is_some_and(|u| u.released && u.use_id == rec.use_id) {
                            return false;
                        }
                        Odd::ReleaseReplayed
                    }
                }
            }
        },
    };
    ledger.count(odd);
    true
}

/// A fresh use id for an admission at this node: unique per call (the HLC ticks once for it).
pub(crate) fn new_use_id(ctx: &TaskCtx, marker_key: &str, attempt_id: &str) -> String {
    use sha2::{Digest, Sha256};
    let mut h = Sha256::new();
    h.update(ctx.node_id.to_string().as_bytes());
    h.update([0]);
    h.update(marker_key.as_bytes());
    h.update([0]);
    h.update(attempt_id.as_bytes());
    h.update(ctx.hlc.tick().to_le_bytes());
    h.finalize()[..16].iter().map(|b| format!("{b:02x}")).collect()
}

/// **Record a use this door is about to admit**: the journal (fsynced), then the signed marker in the KV with its
/// receipt read. Every outcome of the write is named, and only one admits:
///
/// - `Ok(Current)` — `Applied` or `AlreadyCurrent`: the marker is the key's value. The call may run.
/// - `Ok(Superseded)` — `Superseded` (or an outcome this code does not know): a newer value holds the key, written
///   after this door's read. The call is refused [`GRANT_USE_SUPERSEDED`] and **the use stands** in the journal: the
///   grant reads used at this door.
/// - `Ok(NotStored)` — `Refused`: the store's live-entry cap applied nothing, so this node's key is as it was read,
///   *never written*, and a call admitted now would leave no marker here. The call is refused
///   [`GRANT_USE_NOT_STORED`] and **the use stands** in the journal — spent at this door, though nothing ran. Since
///   engineering review ER43 the refused marker is neither on the WAL nor gossiped (the required-sync write checks the
///   cap first); the use still stands, failing closed, because a concurrent write can take the last room between that
///   check and the apply, and then the synced marker may replay after a restart (`ReceiptError::StoreFull`'s doc).
/// - `Err(reason)` — the use or the marker is not on disk. Nothing is remembered, the caller gives its in-memory
///   claim back, and nothing is spent.
pub(crate) async fn record_use(ctx: &Arc<TaskCtx>, marker_key: &str, use_id: &str, until_ms: u64) -> Result<MarkerWrite, String> {
    use mycelium_core::receipt::LocalApplication;
    let now = ctx.hlc.moment();
    ctx.grant_uses.record_use(marker_key, use_id, now, until_ms).await?;
    let Some(rec) = UseRecord::signed(ctx, UseKind::Use, marker_key, use_id, until_ms) else { return Err(format!("{marker_key} is not a marker key")) };
    #[cfg(test)]
    {
        let hook = ctx.grant_uses.before_marker_write.lock().unwrap_or_else(|e| e.into_inner()).take();
        if let Some(hook) = hook {
            hook();
        }
    }
    match super::state_machine::write_owned_kv_reporting(ctx, marker_key, rec.to_bytes()).await {
        Ok(LocalApplication::Applied | LocalApplication::AlreadyCurrent) => Ok(MarkerWrite::Current),
        Ok(LocalApplication::Refused) => {
            ctx.grant_uses.count(Odd::NotStored);
            Ok(MarkerWrite::NotStored)
        }
        // `Superseded`, and — the enum is `#[non_exhaustive]` — anything added later: not *current*, so not admitted.
        Ok(_) => {
            ctx.grant_uses.count(Odd::Superseded);
            Ok(MarkerWrite::Superseded)
        }
        Err(reason) => {
            // The marker is not on disk, so the call does not run and the use is given back — in the journal too,
            // or a restart would read a use that admitted nothing.
            if let Err(e) = ctx.grant_uses.record_release(marker_key, use_id, now.wall_ms).await {
                tracing::warn!(key = marker_key, error = %e, "grant use: the marker was not written and the journal did not take the release; the grant stays spent at this door");
            }
            Err(reason)
        }
    }
}

/// Does `marker_key` hold **this node's own marker for `use_id`** — the record this door wrote when it admitted the
/// call, still the key's value?
fn holds_own_marker(ctx: &TaskCtx, marker_key: &str, use_id: &str) -> Option<UseRecord> {
    let held = ctx.kv_state.store.pin().get(marker_key).and_then(|e| e.data.clone());
    held.and_then(|bytes| serde_json::from_slice::<UseRecord>(&bytes).ok())
        .filter(|rec| rec.kind == UseKind::Use && rec.use_id == use_id && rec.node == ctx.node_id.to_string() && rec.verifies_at(ctx, marker_key))
}

/// **Release the use `use_id` this door made at `marker_key`**, for a call this node knows did not run. **The
/// journal is written last**: a release that is not given back leaves the journal showing the use, so the door
/// reads used even once nothing is left at the key. In order:
///
/// 1. the key must hold **this door's own marker for that use**. If it holds anything else — another door's marker
///    (two doors admitted at once), a tombstone, any other value — nothing is written, the use stands and it is
///    counted (`superseded`). A value that lands between this check and the write still loses to the release under
///    LWW: stated, D12's window;
/// 2. the signed release is written over the marker, and its receipt read: anything but *current* (`Superseded`;
///    `Refused`, which cannot happen over a live marker — an overwrite of a live key is outside the cap) leaves the
///    use standing, counted. A write that is not on disk leaves it standing too;
/// 3. only then is the release appended to the journal. If the journal does not take it the use stands at this
///    door — the key holds the release, which every other door reads as used; this door reads used from its
///    journal, and counts nothing until the journal has forgotten the use (then `release_replayed`): spent, the
///    safe side.
///
/// `true` only when all three held: the grant then reads unused at this door.
pub(crate) async fn release_use(ctx: &Arc<TaskCtx>, marker_key: &str, use_id: &str) -> bool {
    let Some(held) = holds_own_marker(ctx, marker_key, use_id) else {
        ctx.grant_uses.count(Odd::Superseded);
        return false;
    };
    // The release names the same window as the use it releases, by construction: from the held marker's own signed
    // body, not from the ledger, which may have pruned the use (#794's round-4 review, E4).
    let until_ms = held.until_ms;
    let Some(rec) = UseRecord::signed(ctx, UseKind::Release, marker_key, use_id, until_ms) else { return false };
    match super::state_machine::write_owned_kv_reporting(ctx, marker_key, rec.to_bytes()).await {
        Ok(application) if application.is_current() => {}
        Ok(_) => {
            ctx.grant_uses.count(Odd::Superseded);
            return false;
        }
        Err(e) => {
            tracing::warn!(key = marker_key, error = %e, "grant use: the signed release was not written; the marker stands and the grant stays spent at this door");
            return false;
        }
    }
    if let Err(e) = ctx.grant_uses.record_release(marker_key, use_id, ctx.hlc.moment().wall_ms).await {
        tracing::warn!(key = marker_key, error = %e, "grant use: the release was written and not journaled; the grant stays spent at this door");
        return false;
    }
    true
}

#[cfg(test)]
mod format_tests {
    use super::{Entry, UseRecord};

    /// **The memory of endings makes room before it refuses, and says what it refused** (#1167): full of endings that are over, it takes the
    /// next; full of ones that are not, it counts what found no room. A restart reads them back, and not those that are over.
    #[tokio::test]
    async fn the_memory_of_endings_makes_room_and_counts_what_found_none() {
        let dir = std::env::temp_dir().join(format!("grant-endings-{}", crate::test_util::alloc_port()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        let path = dir.join("uses.journal");
        let ledger = super::GrantUseLedger::default();
        ledger.open_journal(&path, 1).unwrap();
        let refused = || ledger.ended_refused.load(super::Ordering::Relaxed);
        ledger.remember_ended((0..super::ENDED_AT_MOST).map(|i| format!("x{i}")).collect(), 1, 1_000).await.unwrap();
        ledger.remember_ended(vec!["early".into(), "x1".into()], 999, 2_000).await.unwrap();
        assert_eq!((ledger.remembers_ended("early"), refused()), (false, 1), "one is new, and there is no room");
        ledger.remember_ended(vec!["real".into()], 1_000, 2_000).await.unwrap();
        assert_eq!((ledger.remembers_ended("real"), ledger.ended_len(), refused()), (true, 1, 1));
        drop(ledger.close_journal());
        let again = super::GrantUseLedger::default();
        again.open_journal(&path, 1_500).unwrap();
        assert_eq!((again.remembers_ended("real"), again.ended_len(), again.undecoded.load(super::Ordering::Relaxed)), (true, 1, 0));
        let _ = std::fs::remove_dir_all(&dir);
    }

    /// **A grant that was used stays used, whatever the clock said for a while**: it was a day ahead, a use was recorded and the memory pruned then, and
    /// the clock came back; while the node ran, and with a restart before it came back or after. Seen failing with the memory pruned by the time that
    /// decides ends, and with a start that takes the newest time alone.
    #[tokio::test]
    async fn a_used_grant_stays_used_after_the_clock_was_a_day_ahead() {
        use mycelium_core::decision_clock::DecisionClock;
        const T: u64 = 1_800_000_000_000;
        const DAY: u64 = 86_400_000;
        for restart in ["none", "while it was ahead", "after it came back"] {
            let dir = std::env::temp_dir().join(format!("grant-use-leap-{}", crate::test_util::alloc_port()));
            let path = dir.join("grants").join("uses.journal");
            let started = |at: u64| {
                let (clock, ledger) = (DecisionClock::new(at), super::GrantUseLedger::default());
                clock.was(crate::agent::grant_journals::readings(&path));
                ledger.open_journal(&path, clock.at(at).forget_ms).unwrap();
                (clock, ledger)
            };
            let (mut clock, mut ledger) = started(T);
            ledger.record_use("used", "u1", clock.at(T), T + 3_600_000).await.unwrap();
            ledger.prune_at.store(0, super::Ordering::Relaxed);
            ledger.record_use("in the leap", "u2", clock.at(T + DAY), T + DAY + 60_000).await.unwrap();
            if restart == "while it was ahead" {
                drop(ledger.close_journal());
                (clock, ledger) = started(T + DAY + 1_000);
            }
            if restart == "after it came back" {
                drop(ledger.close_journal());
                (clock, ledger) = started(T + 2_000);
            }
            ledger.prune_at.store(0, super::Ordering::Relaxed);
            ledger.record_use("later", "u3", clock.at(T + 3_000), T + 60_000).await.unwrap();
            let (held, now) = (ledger.own("used").map(|u| u.use_id), clock.at(T + 3_000));
            drop(ledger.close_journal());
            let _ = std::fs::remove_dir_all(&dir);
            assert_eq!((held.as_deref(), now.ended_ms, clock.set_back()), (Some("u1"), T + 3_000, 1), "restart: {restart}");
        }
    }

    /// **What a use and a release sign is what the vectors state**, made without this code. The states are the record's own
    /// JSON without its signature, so its fields' names are pinned with it.
    #[test]
    fn a_use_records_payload_is_the_vectors() {
        let file: serde_json::Value = serde_json::from_str(include_str!("../../tests/fixtures/sig-v3/grant__use.json")).unwrap();
        for vector in file["vectors"].as_array().unwrap() {
            let record: UseRecord = serde_json::from_value(vector["states"].clone()).unwrap();
            assert_eq!(serde_json::to_value(&record).unwrap(), vector["states"]);
            let ours: String = record.payload().iter().map(|b| format!("{b:02x}")).collect();
            assert_eq!(ours, vector["payload_hex"].as_str().unwrap());
        }
    }

    /// **The grant-use journal's entry format is pinned** (#794's round-3 review): a use and a release, read from the
    /// checked-in golden file and written out to the same bytes. A door restarted under a later build of this major version
    /// reads every entry an earlier one wrote; one of 2.x is not an entry (the start is refused before, `grant_journals`).
    #[test]
    fn the_grant_use_journal_format_is_pinned_by_a_golden_file() {
        use super::super::grant_journals::{decode, encode};
        let golden = include_str!("../../tests/fixtures/grant-use-journal/entries.jsonl");
        let entries: Vec<Entry> = golden.lines().map(|l| decode(l.as_bytes()).expect("a golden entry decodes")).collect();
        assert!(matches!(&entries[..], [Entry::Used { until_ms: 1_794_872_800_000, .. }, Entry::Released { .. }]));
        for (entry, line) in entries.iter().zip(golden.lines()) {
            assert_eq!(String::from_utf8(encode(entry).unwrap()).unwrap(), line, "written back byte for byte");
        }
        let of_2x = include_str!("../../tests/fixtures/grant-use-journal/2.x.jsonl");
        assert_eq!(of_2x.lines().filter_map(|l| decode::<Entry>(l.as_bytes())).count(), 0);
        let of_a_later_form = golden.lines().next().unwrap().replacen(r#""v":3"#, r#""v":4"#, 1);
        assert!(decode::<Entry>(of_a_later_form.as_bytes()).is_none(), "a form this build does not know");
    }
}
