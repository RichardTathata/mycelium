//! Persisted-by-peer replica sync — contracts axis item 1 PR 4b.
//!
//! PR 4a measured that the origin of a write **cannot observe that write's propagation**: an
//! update's `sender` is its originating node across every hop, fan-out excludes the origin, and
//! anti-entropy re-attributes what it delivers to the receiver, so no inbound frame says *a peer
//! holds your write* (`docs/design/contracts-receipts.md` §1a). Watching the gossip stream for
//! evidence therefore cannot work, however the predicate is written.
//!
//! So this asks instead. The origin sends each peer the operation's identity; the peer answers
//! about its **own** state, and the answer is the evidence. Three consequences follow, and each is
//! the reason a simpler design was rejected:
//!
//! - **No wire change.** The exchange rides the existing RPC layer (Layer II individual-scope
//!   signals). A peer that does not serve this kind simply never answers, which reads as *unknown*, not *did not
//!   persist*.
//! - **No retained operation status.** The peer answers from live state: does my store hold this
//!   exact stamp and content, and is my WAL synced past it? Nothing is remembered per operation,
//!   so there is no table to size, expire, or explain when a query arrives late. That is the same
//!   conclusion §9a reached for the prepared write, for the same reason.
//! - **No per-entry durability tracking.** Records append in order to one file, so a single
//!   `fdatasync` ([`WalHandle::sync`](mycelium_core::persistence::WalHandle::sync)) establishes
//!   durability for **everything already appended**. Checking the store, then syncing, then
//!   answering is sound without the node knowing when any particular record reached disk.
//!
//! **What an answer establishes, exactly.** [`Answer::Persisted`] from peer P means: P's store held
//! this key at this exact HLC stamp with this exact content when P read it; after that read P found
//! **no inbound record between its apply and the WAL's channel**, and then **no skipped WAL append**
//! (read in that order — see [`answer`]); and the `fdatasync` P then queued behind them returned
//! `Ok` — so P holds the record across its own crash and restart, because replay restores it.
//!
//! The middle clause is not decoration. The rung rested on an implication — *the store holds it,
//! therefore its record was appended* — that the inbound path breaks: a received update is applied
//! to the store and **then** appended, and in `Async`/`Os` that append is a `try_send` which drops
//! on a full queue and still answers `Ok`. A peer under write-ahead-log backpressure held the value
//! with no record and answered `Persisted` for something replay could never restore. It now declines
//! the claim instead, because it cannot tell whether *this* record was the one it dropped — and
//! per-entry durability tracking is exactly what the contracts record declined (§1a).
//! Found by the Phase-C adversarial audit (items 1+2+7).
//!
//! **The apply-to-append window.** The dropped-append counter is bumped *after* the apply, so it
//! cannot close the window before the append is made: a query arriving while the receive path sits
//! between the two found the value, saw no drop, synced a WAL the record had not yet entered, and
//! answered `Persisted` for a record a crash at that moment would lose (external review 2026-10-31,
//! F3, reproduced by its deterministic probe). Every inbound record is now counted from **before**
//! its apply until it is on the WAL's channel ([`WalHandle::begin_inbound`],
//! [`WalHandle::append_inbound`] — enqueue is enough because this answer's sync rides the same
//! channel behind it), on all three inbound
//! sites — a `Data` frame, a `SignedData` frame, an anti-entropy entry — which share one helper in
//! `mycelium_core::connection`; this answer reads the count after its store check and declines while
//! it is non-zero. A window abandoned without its append (a cancelled connection task, a panic)
//! counts a dropped append as well. Invariant 1 (*apply, then persist*) is unchanged — the plan's
//! decision D3.
//!
//! What the count does **not** do: it is one number for the node, not per record, so a node that is
//! receiving answers `Failed` for *any* record while *any* inbound record is in flight, and a busy
//! peer is asked again on the origin's next round more often (`collect` retries until its deadline).
//! It covers the inbound path only — a node's own local writes also apply before they append, but a
//! receipt never asks a node about its own write (the origin is never queried). And `Persisted` is
//! still the rung the record names, not a promise about the disk beyond `fdatasync`.
//!
//! [`WalHandle::begin_inbound`]: mycelium_core::persistence::WalHandle::begin_inbound
//! [`WalHandle::append_inbound`]: mycelium_core::persistence::WalHandle::append_inbound
//!
//! It does **not** mean P will hold it forever: a later write supersedes it
//! like any other value. That is the *replica sync* rung and nothing above it — no destination
//! commit, no claim about any other peer (`docs/design/contracts-receipts.md` §2.1).
//!
//! **What a non-answer establishes.** Nothing. A peer that is unreachable, slow, mid-restart, or
//! running a version without this handler lands in [`ReplicaSync::missing`], which the record
//! defines as *asked and did not report — unknown, not "did not persist"*. A timeout is never a
//! negative anywhere on this axis, and it is not one here.

use bytes::{BufMut, Bytes, BytesMut};
use mycelium_core::receipt::{content_hash, ReplicaSync};
use mycelium_core::NodeId;
use std::{collections::{HashMap, HashSet}, sync::Arc, time::Duration};

use super::TaskCtx;

/// RPC kind for the persisted-by-peer query. Versioned in the name: a future incompatible
/// question is a new kind, never a reinterpreted payload, so an old peer answers the old question
/// or not at all.
pub(crate) const RPC_KIND: &str = "sys.replica-sync.v1";

/// How long the origin waits for one peer. Bounded independently of the caller's overall deadline
/// so a peer that lost one question is asked again within it.
const PER_PEER_TIMEOUT: Duration = Duration::from_secs(5);

/// Gap between rounds when some peer has not yet answered `Persisted`.
const RETRY_INTERVAL: Duration = Duration::from_millis(100);

/// What a peer says about one operation. Encoded as a single leading byte.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum Answer {
    /// The store holds this exact stamp and content, and the WAL sync returned `Ok`.
    Persisted,
    /// The store does not hold this operation — absent, or superseded by a different value.
    /// Says nothing about whether it was ever persisted here.
    NotHeld,
    /// This node has no persistence configured, so it never promised durability for anything.
    /// Distinct from [`Failed`](Self::Failed): nothing was attempted, nothing broke.
    NotConfigured,
    /// The operation is held, but durability could not be established now (the writer is gone, or
    /// the `fdatasync` failed). Denies nothing — the record may well be on disk.
    Failed,
}

impl Answer {
    fn tag(self) -> u8 {
        match self {
            Answer::Persisted => 0,
            Answer::NotHeld => 1,
            Answer::NotConfigured => 2,
            Answer::Failed => 3,
        }
    }
    fn from_tag(b: u8) -> Option<Self> {
        Some(match b {
            0 => Answer::Persisted,
            1 => Answer::NotHeld,
            2 => Answer::NotConfigured,
            3 => Answer::Failed,
            _ => return None,
        })
    }
}

/// The operation's identity as it travels to a peer: stamp, content, key.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) struct Query {
    pub(crate) stamp: u64,
    pub(crate) content_hash: u64,
    pub(crate) key: Arc<str>,
}

pub(crate) fn encode_query(q: &Query) -> Bytes {
    let mut b = BytesMut::with_capacity(16 + q.key.len());
    b.put_u64_le(q.stamp);
    b.put_u64_le(q.content_hash);
    b.extend_from_slice(q.key.as_bytes());
    b.freeze()
}

/// Decodes a query. Returns `None` for anything malformed — a short frame or a non-UTF-8 key is
/// refused, never guessed at, so a corrupted question cannot be answered as though it were a
/// different one.
pub(crate) fn decode_query(b: &[u8]) -> Option<Query> {
    if b.len() < 16 {
        return None;
    }
    let stamp = u64::from_le_bytes(b[0..8].try_into().ok()?);
    let content_hash = u64::from_le_bytes(b[8..16].try_into().ok()?);
    let key = std::str::from_utf8(&b[16..]).ok()?;
    if key.is_empty() {
        return None;
    }
    Some(Query { stamp, content_hash, key: Arc::from(key) })
}

pub(crate) fn encode_answer(a: Answer) -> Bytes {
    Bytes::from(vec![a.tag()])
}

pub(crate) fn decode_answer(b: &[u8]) -> Option<Answer> {
    Answer::from_tag(*b.first()?)
}

/// Answers one query from this node's own state.
///
/// Ordering matters and is the point: the store is checked **before** the sync, so a value that
/// arrives between the two cannot be reported as this operation; and the sync happens **after** the
/// match, so `Ok` covers the append that carried it. A `NotHeld` answer short-circuits without
/// touching the disk, which keeps the common case (a superseded key) cheap.
pub(crate) async fn answer(ctx: &TaskCtx, q: &Query) -> Answer {
    let held = {
        let guard = ctx.kv_state.store.pin();
        match guard.get(q.key.as_ref()) {
            None => false,
            Some(entry) => {
                let is_tombstone = entry.data.is_none();
                let value: &[u8] = entry.data.as_deref().unwrap_or(&[]);
                entry.timestamp == q.stamp
                    && content_hash(q.key.as_ref(), value, is_tombstone) == q.content_hash
            }
        }
    };
    if !held {
        return Answer::NotHeld;
    }
    match ctx.wal.get() {
        None => Answer::NotConfigured,
        Some(wal) => {
            // The rung rested on an implication: *the store holds it, therefore its record was
            // appended*. On the inbound path that is false — `connection.rs` applies to the store
            // and **then** appends, and in `Async`/`Os` the append is a `try_send` that drops on a
            // full queue and still answers `Ok`. A peer under backpressure therefore held the value
            // with no WAL record and answered `Persisted` for something replay could never restore.
            //
            // This node cannot tell whether *this* record was the one it dropped — per-entry
            // durability tracking is what the record declined (§1a) — so once it has dropped any
            // append it stops claiming the rung rather than claiming it wrongly, until a snapshot that
            // began after the drop has put the store on disk. The origin reads
            // that as `Failed`: durability not established here, which is exactly true.
            // Found by the Phase-C adversarial audit (items 1+2+7).
            //
            // Two counts, and their order is load-bearing (R8's review round 1). In flight first:
            // the store is read above, so this load comes after it, and an inbound record found
            // there that is not yet on the WAL's channel is counted here (`WalHandle::begin_inbound`;
            // a sync covers only what is already queued — external review 2026-10-31, F3). Dropped
            // second: a window that closes without its append counts the drop **before** it
            // releases the in-flight count (`Release`), so an `Acquire` load that sees that release
            // at zero makes the drop visible to the load below. Read the other way round, an answer
            // could see no drop, then — the window closing between the two loads — nothing in
            // flight, and report `Persisted` for the record that was dropped.
            if wal.inbound_in_flight() > 0 {
                return Answer::Failed;
            }
            #[cfg(test)]
            wal.answer_pause_point().await;
            if wal.uncovered_drops() > 0 {
                return Answer::Failed;
            }
            match wal.sync().await {
                // Asked again: the record found in the store may be a local write's, still waiting for room in the log's queue
                // ahead of this sync when the count was read. One that gave up since left the queue only after it was
                // counted (`OnItsWay`), so a sync that got past it is answered with the count already raised.
                Ok(()) if wal.uncovered_drops() > 0 => Answer::Failed,
                Ok(()) => Answer::Persisted,
                Err(_) => Answer::Failed,
            }
        }
    }
}

/// How long fewer peers than were asked for could answer [`Answer::Persisted`] before a caller that named a number is told so. Not at the first
/// look: a node that has just started knows nobody yet, and a peer may be coming back.
const TOO_FEW_FOR: Duration = Duration::from_secs(1);

/// What [`ask`] found.
pub(crate) struct Replicas {
    /// Who holds the operation on disk, and who of this node's list did not say so.
    pub(crate) sync: ReplicaSync,
    /// How many of those have said that they have no `[persistence]`.
    pub(crate) without_persistence: usize,
    /// Fewer peers than were asked for could ever have answered [`Answer::Persisted`], and that is why it ended.
    pub(crate) too_few: bool,
}

/// Asks every current peer whether it holds `query`, concurrently, and returns the receipt: when all have answered
/// [`Answer::Persisted`], or at `deadline`.
pub(crate) async fn collect(ctx: &Arc<TaskCtx>, query: Query, deadline: Duration) -> ReplicaSync {
    ask(ctx, query, deadline, None).await.sync
}

/// Asks every current peer whether it holds `query`, each by itself, and reads the answers as they come, so one that is silent holds up nobody.
///
/// **When it ends.** With `enough`: as soon as that many have answered [`Answer::Persisted`]; or, once for [`TOO_FEW_FOR`] fewer could, with
/// [`Replicas::too_few`]. Without: when everybody has. And at `deadline` in any case.
///
/// `persisted_by` names only peers that answered [`Answer::Persisted`]; **everyone else is
/// `missing`** — including peers that answered `NotHeld`, `NotConfigured` or `Failed`. That
/// grouping is deliberate: the receipt's two lists are *established* and *unknown*, and none of
/// those three answers establishes that the peer does not hold the operation. `Failed` in
/// particular denies nothing at all.
///
/// The origin is never queried and never counted. A peer that answered `NotHeld` or `Failed` is asked again every [`RETRY_INTERVAL`]:
/// the commonest reason for a `NotHeld` immediately after a write is that gossip has not delivered it yet. With `enough`, one that answered
/// `NotConfigured` is not: its process has no log and gets none.
pub(crate) async fn ask(ctx: &Arc<TaskCtx>, query: Query, deadline: Duration, enough: Option<usize>) -> Replicas {
    let started = tokio::time::Instant::now();
    let payload = encode_query(&query);
    let mut persisted_by: Vec<NodeId> = Vec::new();
    let mut without: HashSet<NodeId> = HashSet::new();
    // Whom a question is open to, by its task.
    let mut asked: HashMap<tokio::task::Id, NodeId> = HashMap::new();
    let mut too_few_since: Option<Duration> = None;
    // Dropped with this call, and the questions still open with it.
    let mut answers = tokio::task::JoinSet::new();

    loop {
        // Re-read the peer set each round: a peer that joins mid-window is a peer we should ask,
        // and one that left should not be waited on.
        let missing: Vec<NodeId> =
            ctx.peers.pin().keys().filter(|p| !persisted_by.contains(p)).cloned().collect();
        let elapsed = started.elapsed();
        let remaining = deadline.saturating_sub(elapsed);
        let without_persistence = missing.iter().filter(|p| without.contains(p)).count();
        let too_few = enough.is_some_and(|n| persisted_by.len() + missing.len() - without_persistence < n);
        too_few_since = too_few.then(|| too_few_since.unwrap_or(elapsed));
        let done = match enough {
            Some(n) => persisted_by.len() >= n,
            // Either every peer has answered, or there are none. Both are answers.
            None => missing.is_empty(),
        };
        if done || remaining.is_zero() || too_few_since.is_some_and(|since| elapsed - since >= TOO_FEW_FOR) {
            return Replicas { sync: ReplicaSync::new(persisted_by, missing), without_persistence, too_few: too_few && !done };
        }

        for peer in missing {
            if (enough.is_some() && without.contains(&peer)) || asked.values().any(|p| *p == peer) {
                continue;
            }
            let (ctx, payload, per_peer) = (Arc::clone(ctx), payload.clone(), PER_PEER_TIMEOUT.min(remaining));
            let to = peer.clone();
            let task = answers.spawn(async move {
                let reply = super::rpc::rpc_call_ctx(&ctx, to.clone(), Arc::from(RPC_KIND), payload, per_peer).await;
                (to, reply.ok().and_then(|b| decode_answer(&b)))
            });
            asked.insert(task.id(), peer);
        }

        // A peer that has not answered `Persisted` is very often one the write has not reached
        // yet — gossip is in flight, not broken. Asking again until the deadline is what makes
        // this verb usable immediately after a write, rather than only after some unstated
        // settling time the caller would have to guess at.
        let next_round = tokio::time::sleep(RETRY_INTERVAL.min(remaining));
        tokio::pin!(next_round);
        let mut again = Vec::new();
        loop {
            let answered = tokio::select! {
                _ = &mut next_round => break,
                Some(answered) = answers.join_next_with_id() => answered,
            };
            match answered {
                Ok((_, (peer, Some(Answer::Persisted)))) => {
                    persisted_by.push(peer);
                    // The caller's number, or perhaps everybody: looked at above.
                    if enough.map_or(answers.is_empty(), |n| persisted_by.len() >= n) {
                        break;
                    }
                }
                Ok((task, (peer, answer))) => {
                    if answer == Some(Answer::NotConfigured) {
                        without.insert(peer);
                    }
                    again.push(task);
                }
                // Its question failed in this node: the peer is asked again.
                Err(e) => again.push(e.id()),
            }
        }
        for task in again {
            asked.remove(&task);
        }
    }
}

/// Serves the persisted-by-peer query for the life of the agent.
///
/// Registered by **every** node at start, gateway or not: any node can hold a replica, so any node
/// may be asked. The receiver is [`ServiceHandle::rpc_rx`], which verifies the caller-context
/// envelope at the receive boundary (item 7), so an unverified or forged query is refused there and
/// never reaches this loop.
pub(crate) fn serve(agent: &crate::GossipAgent) {
    let mut rx = agent.service().rpc_rx(RPC_KIND);
    let ctx = Arc::clone(&agent.service().ctx);
    // Detached on purpose: the loop ends when `rpc_rx` yields `None` at shutdown, so there is
    // nothing to join and no handle worth keeping.
    tokio::spawn(async move {
        while let Some(req) = rx.recv().await {
            let payload = req.payload();
            let Some(q) = decode_query(&payload) else {
                // A malformed question is refused, not guessed at. Answering `NotHeld` would be a
                // claim about a key we could not read.
                continue;
            };
            let a = answer(&ctx, &q).await;
            super::rpc::rpc_respond_ctx(&ctx, &req, encode_answer(a));
        }
    });
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_query_round_trips_and_binds_all_three_fields() {
        let q = Query { stamp: 0x0102_0304_0506_0708, content_hash: 0xdead_beef_cafe_f00d,
                        key: Arc::from("k/one") };
        let decoded = decode_query(&encode_query(&q)).expect("round trip");
        assert_eq!(decoded, q);
    }

    #[test]
    fn a_malformed_query_is_refused_never_guessed() {
        assert!(decode_query(&[]).is_none(), "empty");
        assert!(decode_query(&[0u8; 15]).is_none(), "short of the fixed header");
        assert!(decode_query(&[0u8; 16]).is_none(), "header but no key");
        let mut bad = vec![0u8; 16];
        bad.extend_from_slice(&[0xff, 0xfe]);       // not UTF-8
        assert!(decode_query(&bad).is_none(), "non-UTF-8 key");
    }

    #[test]
    fn every_answer_round_trips() {
        for a in [Answer::Persisted, Answer::NotHeld, Answer::NotConfigured, Answer::Failed] {
            assert_eq!(decode_answer(&encode_answer(a)), Some(a));
        }
        assert_eq!(decode_answer(&[]), None, "an empty reply is not an answer");
        assert_eq!(decode_answer(&[9]), None, "an unknown tag is not an answer");
    }
}
