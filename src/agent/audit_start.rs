//! **What a node with no memory does at its start before it seals** (`docs/operations/audit.md`), and how it says later that a second
//! history was its own ([`branch`](BRANCH_TARGET)).
//!
//! A node without `[persistence]` begins with an empty store. If it sealed at once it would begin its audit log again at 0, over the log its peers hold, and
//! every reader that remembers the old one would read two histories for ever. So it asks its peers how far its log goes with them, and until its own store
//! has that, **what it is asked to record waits**: at most [`MAX_WAITING`] records and [`WAIT_MS`]. A record past the bound is refused to its caller, and what
//! waits when the node stops is counted and said. A crash in the wait loses what waits, and nothing counts it.
//!
//! **Only a log ends the asking, never its absence.** A peer that has none of it may have started a moment ago itself, and the one that has it may be the next
//! to connect. So *none* counts once the whole time has passed, whoever said it: the price is that a node that never ran before seals its first record
//! after [`WAIT_MS`]. A peer that is fetching its own log says so, and is asked again.

use super::audit::{AuditAction, AuditOutcome, AuditRecord};
use super::TaskCtx;
use crate::node_id::NodeId;
use serde::{Deserialize, Serialize};
use std::sync::Arc;

/// Asked of a peer: the highest seq it holds of the asker's audit stream.
pub(crate) const RPC_KIND: &str = "sys.audit-head.v1";
/// The most records that wait.
pub(crate) const MAX_WAITING: usize = 1_024;
/// The longest they wait, ms.
pub(crate) const WAIT_MS: u64 = 10_000;
/// The most peers that are asked.
const ASKED: usize = 16;
/// A peer that had no number is asked again after this long.
const AGAIN_MS: u64 = 1_000;
/// How long the answers of others are waited for once one has given a number.
const OTHERS_MS: u64 = 500;
/// The answer of a peer that is fetching its own log.
const LATER: &[u8] = b"later";

/// What became of an event that was given to the audit log.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum AuditSealed {
    /// It is in the log, and this is its content hash, by which it is cited.
    Sealed([u8; 32]),
    /// **It is not in the log yet.** The node has just started without `[persistence]` and is fetching its log from its peers; the record is sealed after
    /// that, in its turn. A stop before then loses it, counted (`audit_waiting_dropped` on `/stats`).
    Waiting,
}

impl AuditSealed {
    /// The record's content hash, once it has one.
    pub fn content_hash(self) -> Option<[u8; 32]> {
        match self {
            Self::Sealed(hash) => Some(hash),
            Self::Waiting => None,
        }
    }
}

/// An event on its way into the log.
#[derive(Debug)]
pub(crate) struct Event {
    pub(crate) hlc: u64,
    pub(crate) principal: String,
    pub(crate) action: AuditAction,
    pub(crate) target: String,
    pub(crate) outcome: AuditOutcome,
    pub(crate) detail: Option<String>,
}

/// Called at start, before anything can seal: whether what is to be recorded waits. Only a node that remembers nothing and has a peer to ask.
pub(crate) fn begin(ctx: &TaskCtx) -> bool {
    if ctx.config.persistence.is_some() {
        return false;
    }
    let mut chain = ctx.audit_chain.lock().unwrap_or_else(|e| e.into_inner());
    if chain.next_seq > 0 {
        return false;
    }
    if let Some(why) = no_memory(&ctx.config, &ctx.node_id) {
        chain.began_without_log = true;
        drop(chain);
        tracing::warn!(node = %ctx.node_id, "audit: {why}");
        return false;
    }
    chain.waiting = Some(Vec::new());
    true
}

/// What a node says at its start, and `mycelium doctor` before it, that keeps an audit log and has nowhere to find it again.
pub(crate) fn no_memory(config: &crate::GossipConfig, node: &NodeId) -> Option<&'static str> {
    (config.tls.is_some() && config.persistence.is_none() && config.bootstrap_peers.iter().all(|p| p == node)).then_some(
        "this node keeps an audit log and has neither [persistence] nor a peer to dial: after a restart it begins the log again at 0, and every node that remembers \
         the old one reads two histories. Give it [persistence], or a bootstrap peer",
    )
}

/// Take what waits, once the log is here or the time is up, and seal it in its order; then nothing waits any more.
fn end(ctx: &TaskCtx) {
    super::audit::restore_chain_head(ctx);
    super::audit::link_first(ctx);
    loop {
        let batch = {
            let mut chain = ctx.audit_chain.lock().unwrap_or_else(|e| e.into_inner());
            let batch = chain.waiting.as_mut().map(std::mem::take).unwrap_or_default();
            if batch.is_empty() {
                chain.waiting = None;
                return;
            }
            batch
        };
        for event in batch {
            let target = event.target.clone();
            if let Err(e) = super::audit::seal_now(ctx, event) {
                drop_waiting(ctx, 1);
                tracing::error!(node = %ctx.node_id, %target, error = %e, "audit: a record that waited for the start was not sealed");
            }
        }
    }
}

fn drop_waiting(ctx: &TaskCtx, n: u64) {
    ctx.audit_chain.lock().unwrap_or_else(|e| e.into_inner()).waiting_dropped += n;
}

/// The node stops while records wait. Sealed now they would begin the log again at 0, so they are not: they are counted, and said.
fn give_up(ctx: &TaskCtx) {
    let left = ctx.audit_chain.lock().unwrap_or_else(|e| e.into_inner()).waiting.take().unwrap_or_default();
    if !left.is_empty() {
        drop_waiting(ctx, left.len() as u64);
        let targets: Vec<&str> = left.iter().take(8).map(|e| e.target.as_str()).collect();
        tracing::error!(node = %ctx.node_id, dropped = left.len(), ?targets, "audit: the node stopped before its log had come from its peers; these records are in no log");
    }
}

/// Ask peers how far this node's log goes, wait until the store has that, and let what waits into the log.
pub(crate) async fn settle(ctx: Arc<TaskCtx>, mut stop_rx: tokio::sync::watch::Receiver<bool>) {
    let arrives = async {
        let key = super::audit::audit_key(&ctx.node_id, asked(&ctx).await);
        while ctx.kv_state.store.pin().get(key.as_str()).is_none() {
            mycelium_core::sim_seam::sleep_ms("audit.start.arrives", 20).await;
        }
    };
    #[cfg(not(test))]
    let wait_ms = WAIT_MS;
    // A test on a loaded machine may ask for longer, where it is not the time that it tests.
    #[cfg(test)]
    let wait_ms = WAIT_MS.max(ctx.audit_history.start_wait_ms.load(std::sync::atomic::Ordering::SeqCst));
    let stopped = tokio::select! {
        biased;
        _ = stop_rx.wait_for(|v| *v) => true,
        () = arrives => false,
        () = mycelium_core::sim_seam::sleep_ms("audit.start.wait", wait_ms) => {
            ctx.audit_chain.lock().unwrap_or_else(|e| e.into_inner()).began_without_log = true;
            tracing::warn!(node = %ctx.node_id, "audit: no peer sent a log of this node in {} s; it goes on from what it has. At a node's first start that is as it should be", WAIT_MS / 1_000);
            false
        }
    };
    if stopped {
        return give_up(&ctx);
    }
    let at = Arc::clone(&ctx);
    if tokio::task::spawn_blocking(move || end(&at)).await.is_err() {
        give_up(&ctx);
    }
}

/// The highest seq any peer holds of this node's stream. **It asks until one names a number**: every peer there is, those that connect meanwhile too, and again
/// whoever had none.
async fn asked(ctx: &Arc<TaskCtx>) -> u64 {
    let mut asking = tokio::task::JoinSet::new();
    // When each may be asked again; `u64::MAX` while it is asked.
    let mut next: std::collections::HashMap<NodeId, u64> = std::collections::HashMap::new();
    let (mut most, mut until) = (None::<u64>, u64::MAX);
    loop {
        let now = mycelium_core::sim_seam::mono_now_ns();
        if most.is_none() {
            let peers: Vec<NodeId> = ctx.peers.pin().keys().filter(|p| **p != ctx.node_id).cloned().collect();
            for peer in peers {
                if next.get(&peer).map_or(next.len() < ASKED, |at| *at <= now) {
                    next.insert(peer.clone(), u64::MAX);
                    let ctx = Arc::clone(ctx);
                    asking.spawn(async move {
                        let answer = super::rpc::rpc_call_ctx(&ctx, peer.clone(), RPC_KIND.into(), bytes::Bytes::from_static(b"?"), std::time::Duration::from_secs(2)).await;
                        (peer, answer.ok())
                    });
                }
            }
        }
        while let Some(answered) = asking.try_join_next() {
            let Ok((peer, answer)) = answered else { continue };
            match answer.as_deref().and_then(|b| <[u8; 8]>::try_from(b).ok()).map(u64::from_le_bytes) {
                Some(seq) => {
                    most = most.max(Some(seq));
                    until = until.min(now.saturating_add(OTHERS_MS * 1_000_000));
                }
                None => drop(next.insert(peer, now.saturating_add(AGAIN_MS * 1_000_000))),
            }
        }
        if let Some(seq) = most.filter(|_| now >= until || asking.is_empty()) {
            return seq;
        }
        mycelium_core::sim_seam::sleep_ms("audit.start.peers", 50).await;
    }
}

/// Answer nodes that ask how far their own stream goes here: eight bytes; or that there is none of it here, or that this node does not know yet.
pub(crate) fn serve(agent: &crate::GossipAgent) {
    let mut rx = agent.service().rpc_rx(RPC_KIND);
    let ctx = Arc::clone(&agent.service().ctx);
    tokio::spawn(async move {
        while let Some(request) = rx.recv().await {
            let fetching = ctx.audit_chain.lock().unwrap_or_else(|e| e.into_inner()).waiting.is_some();
            let answer = match super::audit::highest_signed(&ctx, request.sender()) {
                _ if fetching => LATER.to_vec(),
                Some(seq) => seq.to_le_bytes().to_vec(),
                None => b"none".to_vec(),
            };
            super::rpc::rpc_respond_ctx(&ctx, &request, answer);
        }
    });
}

// ── A branch that is explained ──────────────────────────────────────────────────────────────

/// The target of a record by which a node says that another history was its own too: an [`AuditAction::Admin`] record under its current key.
pub const BRANCH_TARGET: &str = "audit/branch";
/// The most points one such record names.
pub const MAX_BRANCHES: usize = 16;
/// The longest reason it gives, bytes.
pub const MAX_REASON: usize = 256;

#[derive(Serialize, Deserialize)]
struct Named {
    seq: u64,
    content_hash: String,
}

#[derive(Serialize, Deserialize)]
struct Branch {
    branches: Vec<Named>,
    reason: String,
}

/// **A second history the node has explained**: it says in its own log, under its current key, that it signed this record too.
#[derive(Clone, Debug, PartialEq, Eq)]
#[non_exhaustive]
pub struct ExplainedBranch {
    pub seq: u64,
    pub content_hash: [u8; 32],
    pub reason: String,
    /// Who asked the node to say it.
    pub asked_by: String,
    /// The seq of the record that says it.
    pub said_at_seq: u64,
}

pub(crate) fn unhex32(s: &str) -> Option<[u8; 32]> {
    let b: Option<Vec<u8>> = (s.len() == 64 && s.is_ascii()).then(|| (0..32).map(|i| u8::from_str_radix(&s[2 * i..2 * i + 2], 16).ok()).collect())?;
    b?.try_into().ok()
}

/// What `r` explains.
pub(crate) fn explained(r: &AuditRecord) -> Vec<ExplainedBranch> {
    if r.target != BRANCH_TARGET || r.action != AuditAction::Admin {
        return Vec::new();
    }
    let said: Option<Branch> = r.detail.as_deref().and_then(|d| serde_json::from_str(d).ok());
    said.into_iter()
        .flat_map(|b| {
            let reason = b.reason;
            b.branches.into_iter().take(MAX_BRANCHES).filter_map(move |n| {
                Some(ExplainedBranch { seq: n.seq, content_hash: unhex32(&n.content_hash)?, reason: reason.clone(), asked_by: r.principal.clone(), said_at_seq: r.seq })
            })
        })
        .collect()
}

/// **Say in this node's log that the histories through `branches` were its own too**, and why: what ends the conflict at a reader that remembers one of
/// these points, or an earlier one of the same history. `asked_by` is on the record.
pub(crate) fn explain(ctx: &TaskCtx, branches: &[(u64, [u8; 32])], reason: &str, asked_by: &str) -> Result<AuditSealed, crate::error::GossipError> {
    let refuse = |why: &str| crate::error::GossipError::InvalidField { field: "audit", reason: why.into() };
    if branches.is_empty() || branches.len() > MAX_BRANCHES {
        return Err(refuse("name one to sixteen points of the other history, each by its seq and content hash"));
    }
    if reason.trim().is_empty() || reason.len() > MAX_REASON {
        return Err(refuse("say why there are two histories, in at most 256 bytes: it stays in the log for good"));
    }
    let hex = |b: &[u8; 32]| b.iter().map(|x| format!("{x:02x}")).collect::<String>();
    let said = Branch { branches: branches.iter().map(|(seq, h)| Named { seq: *seq, content_hash: hex(h) }).collect(), reason: reason.into() };
    let detail = serde_json::to_string(&said).map_err(|e| refuse(&e.to_string()))?;
    super::audit::seal_and_write(ctx, AuditAction::Admin, asked_by, BRANCH_TARGET, AuditOutcome::Success, Some(detail))
}

#[cfg(test)]
#[path = "audit_start_tests.rs"]
mod tests;
