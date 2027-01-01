//! The newest head this node signed on each of its knowledge streams ([`super::GossipAgent::sign_knowledge_head`]).
//!
//! A head counts under its issuer's present key only, so a node that changes its key signs its heads again. It can do that for what
//! it **holds** and for nothing it reads back: the shared store may hold a head somebody made with its old key. Hence this memory, a
//! node-local journal under `[persistence]`: `{base_path}/{node}/knowledge/own-heads.journal`, one head an entry, the last one of a stream
//! standing.

use super::journal::{read_journal, Journal};
use crate::knowledge::issuer::SignAsMemberError;
use crate::knowledge::store::Head;
use crate::node_id::NodeId;
use std::collections::BTreeMap;
use std::path::{Path, PathBuf};
use std::sync::Arc;

const STREAM: &str = "knowledge/own-heads";
/// Entries beyond the streams' own number at which an open rewrites the journal with the newest of each.
const SPARE: usize = 256;

pub(super) fn path(base: &Path, node: &NodeId) -> PathBuf {
    base.join(node.to_string()).join("knowledge").join("own-heads.journal")
}

/// Lock-order row 98: a `tokio` lock because it is held across the append, so that two heads offered at once cannot both continue the
/// same one.
#[derive(Default)]
pub(super) struct OwnHeads {
    held: tokio::sync::Mutex<Option<Held>>,
    /// The node has shut down: its journal is not opened any more.
    closed: std::sync::atomic::AtomicBool,
}

struct Held {
    newest: BTreeMap<String, Head>,
    /// `None` without `[persistence]`.
    journal: Option<Arc<Journal>>,
}

fn not_kept(e: impl std::fmt::Display) -> SignAsMemberError {
    SignAsMemberError::NotKept(e.to_string())
}

impl Held {
    /// What the journal at `path` holds. An entry that does not read refuses: signing on from fewer heads than were signed is how a node
    /// would make a fork of its own.
    async fn open(path: Option<PathBuf>) -> Result<Self, SignAsMemberError> {
        let Some(path) = path else { return Ok(Self { newest: BTreeMap::new(), journal: None }) };
        let journal = Journal::open(&path, STREAM).map_err(|e| not_kept(format!("{}: {e}", path.display())))?;
        let entries = read_journal(&path).map_err(|e| not_kept(format!("{}: {e}", path.display())))?;
        let mut newest = BTreeMap::new();
        for (i, bytes) in entries.iter().enumerate() {
            let head: Head = serde_json::from_slice(bytes).map_err(|e| not_kept(format!("{}, entry {i}: {e}", path.display())))?;
            newest.insert(head.stream.clone(), head);
        }
        if entries.len() > newest.len() + SPARE {
            let keep: std::collections::HashSet<[u8; 32]> = newest.values().map(Head::digest).collect();
            // It changes nothing if it fails: the journal is as it was, and the next open tries again.
            let _ = journal.rewrite(Box::new(move |b| serde_json::from_slice::<Head>(b).is_ok_and(|h| keep.contains(&h.digest())))).await;
        }
        Ok(Self { newest, journal: Some(journal) })
    }
}

impl OwnHeads {
    async fn held(&self, path: Option<PathBuf>) -> Result<tokio::sync::MappedMutexGuard<'_, Held>, SignAsMemberError> {
        let mut held = self.held.lock().await;
        if held.is_none() {
            if path.is_some() && self.closed.load(std::sync::atomic::Ordering::SeqCst) {
                return Err(not_kept("the node has shut down"));
            }
            *held = Some(Held::open(path).await?);
        }
        Ok(tokio::sync::MutexGuard::map(held, |held| held.as_mut().expect("opened above")))
    }

    /// Hold `head` as its stream's newest, on disk first. Refused unless it continues the one held, or is that one.
    pub(super) async fn take(&self, path: Option<PathBuf>, head: &Head) -> Result<(), SignAsMemberError> {
        let mut held = self.held(path).await?;
        if let Some(last) = held.newest.get(&head.stream) {
            if last == head {
                return Ok(());
            }
            if head.seq <= last.seq || head.prev != Some(last.digest()) {
                return Err(SignAsMemberError::NotContinued { held: last.seq });
            }
        }
        if let Some(journal) = &held.journal {
            journal.append(serde_json::to_vec(head).map_err(not_kept)?).await.map_err(not_kept)?;
        }
        held.newest.insert(head.stream.clone(), head.clone());
        Ok(())
    }

    /// Give the journal's file back, for a node that starts again over the same directory in this process. A head signed from here on is
    /// refused under `[persistence]`; the ones held are still known. Waits for an append under way.
    pub(super) async fn close(&self) -> Option<std::sync::Weak<mycelium_core::persistence::OwnershipLock>> {
        self.closed.store(true, std::sync::atomic::Ordering::SeqCst);
        self.held.lock().await.as_ref().and_then(|h| h.journal.as_ref()).map(|j| j.close())
    }

    /// Every stream's newest head.
    pub(super) async fn all(&self, path: Option<PathBuf>) -> Result<Vec<Head>, SignAsMemberError> {
        Ok(self.held(path).await?.newest.values().cloned().collect())
    }
}

#[cfg(test)]
#[path = "own_heads_tests.rs"]
mod tests;
