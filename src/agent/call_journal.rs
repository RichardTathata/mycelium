//! **The calls this gateway issued, kept over a restart**: `calls/issued.journal`, node-local and never gossiped.
//!
//! One entry is on disk before a call under a `call:` mandate is sent ([`CallJournal::issued`]), and one before a cancel is
//! acknowledged ([`CallJournal::revoked`]); nothing is written when a call ends. After a restart the calls whose window has not ended
//! are held again with the provider each was sent to ([`CallJournal::open`]), so a cancel is the ordinary one: the next checkpoint,
//! forwarded at once. Before this, a restarted gateway knew its calls only from the two records in the gossip KV, which any
//! member can write over, and did not know where they had gone.
//!
//! **The doors find a call again by a digest**, never by a name on the disk: SHA-256 over the file's own salt, the door, the
//! principal, and the A2A task id or the MCP session and request id ([`CallHandle`]). It answers one question, whether this is
//! that call. Only what the file held at the start is looked up so; a call of this process is found in the door's own table.
//!
//! **A file that cannot be read does not stop the start**, unlike the grant journals': forgetting a use lets a grant run twice,
//! forgetting a call lets it run to the end of its window. It is counted and logged, `mycelium doctor` names it, and until
//! it is moved away the gateway writes its calls as one with no journal does: the two KV records, each synced. An entry that does not
//! decode, or is of another form, is passed over and counted.
//!
//! **Trimming** ([`CallJournal::trim`]): at the start and with each collection, once the file holds twice the entries it needs.

use crate::mandate::Moment;
use super::gateway_authority::CallTag;
use super::grant_journals::{decode, encode};
use super::journal::{Journal, JournalError, KeepRecord, RewriteOutcome};
use crate::node_id::NodeId;
use base64::{engine::general_purpose::URL_SAFE_NO_PAD as B64, Engine as _};
use serde::{Deserialize, Serialize};
use sha2::{Digest, Sha256};
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::Arc;

/// The journal's stream identity (one per destination).
const STREAM: &str = "call/issued";

/// How many entries may be with the writer at once; the rest wait here for a place. Less than the journal's queue, which refuses what
/// it has no room for: a gateway can have more calls under way than that, and a call is not refused for coming with many others.
const AT_ONCE: usize = 1_000;

/// The smallest number of entries at which the file is rewritten.
const TRIM_FLOOR: u64 = 1_024;

/// `{base_path}/{node}/calls/issued.journal`.
pub(crate) fn path(base: &Path, node: &NodeId) -> PathBuf {
    base.join(node.to_string()).join("calls").join("issued.journal")
}

/// What a door calls one call by: the door, the caller's principal, and the client's own names for it.
#[derive(Clone, Debug)]
pub(crate) struct CallHandle {
    pub(crate) door: &'static str,
    pub(crate) principal: String,
    /// The A2A task id, or the MCP session and request id.
    pub(crate) names: [String; 2],
}

impl CallHandle {
    pub(super) fn digest(&self, salt: &[u8]) -> [u8; 32] {
        let mut h = Sha256::new();
        for part in [salt, self.door.as_bytes(), self.principal.as_bytes(), self.names[0].as_bytes(), self.names[1].as_bytes()] {
            h.update((part.len() as u64).to_le_bytes());
            h.update(part);
        }
        h.finalize().into()
    }
}

#[derive(Serialize, Deserialize)]
#[serde(tag = "e", rename_all = "lowercase")]
enum Entry {
    /// The file's own salt, its first entry.
    Salt { salt: String },
    /// A call about to be sent to `target`, its window ending at `until_ms`.
    Issued {
        term: String,
        target: String,
        /// What tells the key its cancel is written at ([`CallTag`]): the mandate's signature, which is in no record.
        tag: String,
        at_ms: u64,
        until_ms: u64,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        handle: Option<String>,
    },
    /// The checkpoint `seq` of `term`, which revokes it.
    Revoked { term: String, seq: u64, at_ms: u64, until_ms: u64 },
    /// Calls were dropped from this file by this time; the newest is kept, for the start (`grant_journals::readings`).
    Dropped { at_ms: u64 },
}

/// One call as the file held it at the start.
#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) struct Kept {
    pub(crate) term: String,
    pub(crate) target: NodeId,
    pub(crate) tag: CallTag,
    pub(crate) at_ms: u64,
    pub(crate) until_ms: u64,
    /// The revoking checkpoint's sequence and time, if it was cancelled.
    pub(crate) revoked: Option<(u64, u64)>,
}

struct Open {
    journal: Arc<Journal>,
    /// Written with the first call; one call writes it, the others wait for it.
    salt: tokio::sync::OnceCell<Vec<u8>>,
    /// [`AT_ONCE`] places, given in the order they are asked for.
    places: tokio::sync::Semaphore,
}

impl Open {
    fn new(journal: Arc<Journal>, salt: Option<Vec<u8>>) -> Arc<Self> {
        Arc::new(Self { journal, salt: tokio::sync::OnceCell::new_with(salt), places: tokio::sync::Semaphore::new(AT_ONCE) })
    }
}

/// The journal and what it held at the start, on `CallIssuer`.
#[derive(Default)]
pub(crate) struct CallJournal {
    open: arc_swap::ArcSwapOption<Open>,
    /// The calls of an earlier process that a door may still name, by digest.
    earlier: papaya::HashMap<[u8; 32], String>,
    /// Entries in the file.
    entries: AtomicU64,
    /// The last entry was refused by a writer that takes no more.
    refusing: std::sync::atomic::AtomicBool,
    /// Calls held again at the start.
    pub(crate) restored: AtomicU64,
    /// 1 where the file was there and could not be read or opened.
    pub(crate) unreadable: AtomicU64,
    /// Entries passed over at the start: not decoded, or of another form.
    pub(crate) undecoded: AtomicU64,
    /// Rewrites that failed.
    pub(crate) trims_failed: AtomicU64,
}

/// What the file at `path` holds that `now_ms` has not passed: the salt, the calls, their digests, the entries passed over and all
/// entries. `past` is how long after its window's end a call is still held.
type Read = (Option<Vec<u8>>, Vec<(Kept, Option<[u8; 32]>)>, u64, u64);

fn read(path: &Path, now: Moment, past: u64) -> std::io::Result<Read> {
    let (mut salt, mut undecoded) = (None, 0);
    let mut calls: std::collections::HashMap<String, (Kept, Option<[u8; 32]>)> = Default::default();
    let records = if path.try_exists()? { super::journal::read_journal(path)? } else { Vec::new() };
    let all = records.len() as u64;
    for bytes in records {
        match decode::<Entry>(&bytes) {
            Some(Entry::Salt { salt: s }) => salt = B64.decode(s).ok().filter(|s| s.len() == 32),
            Some(Entry::Issued { term, target, tag, at_ms, until_ms, handle }) => match (target.parse(), CallTag::from_hex(&tag)) {
                (Ok(target), Some(tag)) => {
                    let digest = handle.and_then(|h| B64.decode(h).ok()).and_then(|h| h.try_into().ok());
                    calls.insert(term.clone(), (Kept { term, target, tag, at_ms, until_ms, revoked: None }, digest));
                }
                _ => undecoded += 1,
            },
            Some(Entry::Revoked { term, seq, at_ms, .. }) => {
                if let Some((call, _)) = calls.get_mut(&term) {
                    call.revoked = Some((seq, at_ms));
                }
            }
            Some(Entry::Dropped { .. }) => {}
            None => undecoded += 1,
        }
    }
    let mut calls: Vec<_> = calls.into_values().filter(|(c, _)| !now.back(1).may_forget(c.until_ms.saturating_add(past))).collect();
    calls.sort_by_key(|(c, _)| c.at_ms);
    Ok((salt, calls, undecoded, all))
}

/// **Why `mycelium doctor` names the file at `path`**, if it does: it cannot be read, or holds entries this version passes over.
pub(crate) fn finding(path: &Path) -> Option<String> {
    let lost = "calls from before the restart cannot be cancelled at this gateway";
    match read(path, 0.into(), 0) {
        Err(e) if e.kind() == std::io::ErrorKind::PermissionDenied => Some(format!("{} cannot be seen from this user: run `mycelium doctor` as the node's. Whether the \
                                node can read the calls it has issued is not said here", path.display())),
        Err(e) => Some(format!("{} names the calls this gateway has issued and cannot be read: {e}. The node starts, {lost}, and each new call \
                                costs two synced writes instead of one until the file is moved away", path.display())),
        Ok((_, _, n, _)) if n > 0 => Some(format!("{} holds {n} entries this version does not read. The node starts, and {lost} if one of them names them", path.display())),
        Ok(_) => None,
    }
}

impl CallJournal {
    /// Read the file at `path`, open it for appends, and answer the calls it holds that ended no longer than `past` ago. Run once at start, before
    /// any door serves. A failure is counted and logged, and leaves the gateway without the journal.
    pub(crate) fn open(&self, path: &Path, now: impl Into<Moment>, past: u64) -> Vec<Kept> {
        let opened = read(path, now.into(), past).and_then(|read| Ok((read, Journal::open(path, STREAM)?)));
        let ((salt, calls, undecoded, all), journal) = match opened {
            Ok(opened) => opened,
            Err(e) => {
                self.unreadable.store(1, Ordering::Relaxed);
                tracing::warn!(journal = %path.display(), error = %e, "the journal of the calls this gateway issued cannot be read: calls from before this start \
                                cannot be cancelled here, and each new one costs two synced writes until the file is moved away");
                return Vec::new();
            }
        };
        if undecoded > 0 {
            tracing::warn!(journal = %path.display(), undecoded, "entries of the journal of issued calls were passed over: a call one of them names cannot be cancelled here");
        }
        self.undecoded.store(undecoded, Ordering::Relaxed);
        self.entries.store(all, Ordering::Relaxed);
        let earlier = self.earlier.pin();
        // In the order they were minted, so of two calls a client gave one name the later is found.
        for (call, digest) in &calls {
            if let Some(digest) = digest {
                earlier.insert(*digest, call.term.clone());
            }
        }
        // Without its salt a file's digests answer nothing; the next call written brings a new one.
        self.open.store(Some(Open::new(journal, salt)));
        calls.into_iter().map(|(call, _)| call).collect()
    }

    /// Whether the journal is open and takes entries, as far as the last one showed.
    pub(crate) fn takes_entries(&self) -> bool {
        self.is_open() && !self.refusing.load(Ordering::Relaxed)
    }

    /// Release the journal, as `SpentDecisions::close_journal` does.
    pub(crate) fn close(&self) -> Option<Arc<Journal>> {
        self.earlier.pin().clear();
        self.open.swap(None).map(|o| Arc::clone(&o.journal))
    }

    /// The journal, while it is open.
    #[cfg(feature = "compliance")]
    pub(crate) fn journal(&self) -> Option<Arc<Journal>> {
        self.open.load().as_ref().map(|o| Arc::clone(&o.journal))
    }

    /// Whether the calls are journaled; `false` without `[persistence]`, or where the file could not be read.
    pub(crate) fn is_open(&self) -> bool {
        self.open.load().is_some()
    }

    /// Put `entry` on disk, once there is a place for it.
    async fn append(&self, open: &Open, entry: &Entry) -> Result<(), JournalError> {
        let bytes = encode(entry).map_err(JournalError::Failed)?;
        let Ok(_place) = open.places.acquire().await else { return Err(JournalError::Closed) };
        let appended = open.journal.append(bytes).await;
        // A writer that failed once takes nothing more until a start opens the file again.
        self.refusing.store(matches!(appended, Err(JournalError::Failed(_) | JournalError::Closed)), Ordering::Relaxed);
        appended?;
        self.entries.fetch_add(1, Ordering::Relaxed);
        Ok(())
    }

    /// `entry`, within the time one append may take: **the wait for a place and for the file's salt are in it**. Otherwise each of many callers waits
    /// its own turn at a disk that does not answer, and the last is refused after all the others' time.
    async fn in_time<T>(open: &Open, entry: impl std::future::Future<Output = Result<T, JournalError>>) -> Result<T, JournalError> {
        // A moment more than the append's own bound, so that one which waited for nothing else is counted and logged there.
        let bound = open.journal.ack_timeout() + std::time::Duration::from_millis(100);
        Journal::within(bound, entry).await.unwrap_or(Err(JournalError::DeliveryUnknown))
    }

    /// **The call of `term` is about to be sent to `target`**: on disk when this returns `Ok`. From then on `handle` names this call, and not
    /// one of an earlier process. Not before: a call that is refused leaves the earlier one its name.
    pub(crate) async fn issued(&self, term: &str, target: &NodeId, tag: CallTag, at_ms: u64, until_ms: u64, handle: Option<&CallHandle>) -> Result<(), JournalError> {
        let Some(open) = self.open.load_full() else { return Err(JournalError::Closed) };
        Self::in_time(&open, async {
            let salt = open
                .salt
                .get_or_try_init(|| async {
                    let salt: Vec<u8> = (0..4).flat_map(|_| mycelium_core::sim_seam::rng_u64_from("call/issued-salt", 0).to_le_bytes()).collect();
                    self.append(&open, &Entry::Salt { salt: B64.encode(&salt) }).await.map(|()| salt)
                })
                .await?;
            let digest = handle.map(|h| B64.encode(h.digest(salt)));
            self.append(&open, &Entry::Issued { term: term.to_string(), target: target.to_string(), tag: tag.to_hex(), at_ms, until_ms, handle: digest }).await
        })
        .await?;
        if let Some(handle) = handle {
            self.forget(handle);
        }
        Ok(())
    }

    /// **The call of `term` is revoked by its checkpoint `seq`**: on disk when this returns `Ok`.
    pub(crate) async fn revoked(&self, term: &str, seq: u64, at_ms: u64, until_ms: u64) -> Result<(), JournalError> {
        let Some(open) = self.open.load_full() else { return Err(JournalError::Closed) };
        Self::in_time(&open, self.append(&open, &Entry::Revoked { term: term.to_string(), seq, at_ms, until_ms })).await
    }

    /// The term of an earlier process's call that a door names so.
    pub(crate) fn earlier(&self, handle: &CallHandle) -> Option<String> {
        let digest = self.digest_of_earlier(handle)?;
        self.earlier.pin().get(&digest).cloned()
    }

    /// **`handle` names another call from here on**, or none: the earlier process's is not found by it any more.
    pub(crate) fn forget(&self, handle: &CallHandle) {
        if let Some(digest) = self.digest_of_earlier(handle) {
            self.earlier.pin().remove(&digest);
        }
    }

    fn digest_of_earlier(&self, handle: &CallHandle) -> Option<[u8; 32]> {
        if self.earlier.pin().is_empty() {
            return None;
        }
        Some(handle.digest(self.open.load().as_ref()?.salt.get()?))
    }

    /// Forget the names of calls that `held` no longer knows.
    pub(crate) fn forget_ended(&self, held: impl Fn(&str) -> bool) {
        let earlier = self.earlier.pin();
        let ended: Vec<[u8; 32]> = earlier.iter().filter(|(_, term)| !held(term)).map(|(d, _)| *d).collect();
        for digest in ended {
            earlier.remove(&digest);
        }
    }

    /// **Rewrite the file to the calls that have not ended**, once it holds twice the entries they need. A call that waits for the disk
    /// meanwhile waits for the rewrite too. A failure after the new file took the old one's place refuses every later call
    /// (`call_mandate_not_durable`) until a restart, as with every journal of the node.
    pub(crate) async fn trim(&self, held: usize, now: impl Into<Moment>, past: u64) {
        let now = now.into();
        let Some(open) = self.open.load_full() else { return };
        // A call has at most two entries.
        if self.entries.load(Ordering::Relaxed) < TRIM_FLOOR.max(4 * held as u64) {
            return;
        }
        // On disk before anything goes, as in `SpentDecisions::compact`. After a leap two times count, and a start takes the one it can believe.
        let mut said = Self::in_time(&open, self.append(&open, &Entry::Dropped { at_ms: now.forget_ms })).await;
        if said.is_ok() && !now.is_believed() {
            said = Self::in_time(&open, self.append(&open, &Entry::Dropped { at_ms: now.ended_ms })).await;
        }
        if let Err(e) = said {
            self.trims_failed.fetch_add(1, Ordering::Relaxed);
            tracing::warn!(error = %e, "the journal of issued calls was not trimmed: it did not take the time by which calls would be dropped");
            return;
        }
        let live = move |until_ms: u64| !now.back(1).may_forget(until_ms.saturating_add(past));
        let kept = Arc::new(AtomicU64::new(0));
        let keep: KeepRecord = {
            let kept = Arc::clone(&kept);
            Box::new(move |bytes: &[u8]| {
                let keep = match decode::<Entry>(bytes) {
                    Some(Entry::Salt { .. }) => true,
                    Some(Entry::Issued { until_ms, .. } | Entry::Revoked { until_ms, .. }) => live(until_ms),
                    Some(Entry::Dropped { at_ms }) => at_ms == now.forget_ms || at_ms == now.ended_ms,
                    None => false,
                };
                kept.fetch_add(u64::from(keep), Ordering::Relaxed);
                keep
            })
        };
        let before = self.entries.load(Ordering::Relaxed);
        let failed = match open.journal.rewrite(keep).await {
            Ok(RewriteOutcome::Done(_)) => {
                self.entries.fetch_sub(before.saturating_sub(kept.load(Ordering::Relaxed)), Ordering::Relaxed);
                return;
            }
            Ok(RewriteOutcome::Unchanged(why)) => why.to_string(),
            Err(e) => e.to_string(),
        };
        self.trims_failed.fetch_add(1, Ordering::Relaxed);
        tracing::warn!(error = %failed, "the journal of issued calls was not trimmed");
    }

    /// Test seam: a new file on a disk that takes `takes` a sync, each entry waiting `bound` at most.
    #[cfg(all(test, feature = "compliance"))]
    pub(crate) fn slow_for_test(&self, path: &Path, takes: std::time::Duration, bound: std::time::Duration) {
        let journal = Journal::open_with_slow_sync(path, STREAM, takes).unwrap();
        journal.set_ack_timeout_ms(bound.as_millis() as u64);
        self.open.store(Some(Open::new(journal, None)));
    }

    /// Test seam: a journal whose disk is gone, so every append fails.
    #[cfg(all(test, feature = "compliance"))]
    pub(crate) fn fail_for_test(&self, dir: &Path) {
        let fault = Arc::new(std::sync::atomic::AtomicBool::new(true));
        let journal = Journal::open_with_fault(dir.join("gone.journal"), STREAM, fault).unwrap();
        self.open.store(Some(Open::new(journal, None)));
    }
}
