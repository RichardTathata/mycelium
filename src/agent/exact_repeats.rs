//! **§9 O14: a provider does not re-process an exact repeat of an envelope it has verified.** A gateway signs a
//! cancel-forward's envelope once and re-sends those bytes ([`call_cancel`](super::call_cancel)'s `forward`); the
//! receiver of the cancel kind looks the received frame up here **before** its receive boundary verifies it
//! ([`RpcRequestRx::recv`](super::rpc::RpcRequestRx::recv)), and a match is answered from the answer the provider
//! already gave to those bytes, or joins the one still in progress — no signature check, no replay window, no new work.
//!
//! # Who promises what
//!
//! - **The gateway** promises to keep offering a cancel until it is answered, and paces its own re-sends; signing once
//!   is how it makes its own repeats recognisable.
//! - **The provider** promises to act on and answer each distinct cancel it accepts. It does not promise to verify the
//!   same bytes twice: identical bytes carry the identical signature, so a frame identical to one it **verified** is
//!   the genuine envelope, and its answer is the one already given. It answers **only from its own answer**.
//!
//! # What a match is, and is not
//!
//! - The key is the SHA-256 of the whole frame after the RPC correlation nonce — the signed envelope and the payload
//!   it signs. Never a term id or an envelope id: a forger who sent a copy first would then have the genuine cancel
//!   discarded as its repeat. A frame enters the set only **after** it verified, signed (`CallerAttestation::Signed`),
//!   so a forged copy arriving first enters nothing and the genuine frame takes the full path.
//! - A match is answered only to the envelope's own `via` — the sender it was verified as — and never to a removed
//!   member (closure plan C5); otherwise it is dropped unanswered and counted. The answer goes by the shared path
//!   only, as a receive-boundary refusal does: the lane carries a reply only for a request verified at its boundary.
//! - The second copy of one send (the control lane's twin, same RPC nonce) is a late duplicate, as before: dropped,
//!   counted `control_late_duplicates`, never answered twice.
//! - An entry expires with the replay window — when its envelope's issue time falls past
//!   [`CALLER_CONTEXT_MAX_AGE_MS`](super::gateway_caller::CALLER_CONTEXT_MAX_AGE_MS) + the drift bound, the point at
//!   which `verify` would refuse the frame as stale — and the set holds at most [`MAX_EXACT_REPEATS`]. Full, a verified
//!   frame is not remembered (counted `full`), and a repeat of it takes the full path, where the replay window drops
//!   it unanswered: the provider's intake is protected less, never its answers made up.
//!
//! **No lock:** a `papaya` map, atomics, and a `OnceLock` per entry.

use std::sync::atomic::{AtomicU64, AtomicUsize, Ordering};
use std::sync::{Arc, OnceLock};
use std::time::Duration;

use bytes::Bytes;

use super::gateway_caller::{CallerAttestation, GatewayCaller};
use super::rpc::RpcRequest;
use super::TaskCtx;
use crate::node_id::NodeId;

/// The most verified frames a receiver remembers at once.
pub(crate) const MAX_EXACT_REPEATS: usize = 16_384;

/// The most repeats that wait at once on one answer still in progress; past it a repeat is dropped unanswered.
const MAX_WAITERS_PER_ENTRY: usize = 8;

/// The most correlation nonces an entry keeps to tell a send's late twin from a re-send.
const MAX_NONCES_PER_ENTRY: usize = 32;

/// How long a repeat waits on an answer still in progress: the provider's confirm wait and a second's room, as a
/// joined repeat of the same term does (`call_cancel::serve`).
const JOIN_WAIT_MS: u64 = super::call_cancel::CANCEL_CONFIRM_WAIT_MS + 1_000;

/// The SHA-256 of a request's frame after its correlation nonce, if it carries an envelope.
fn key(req: &RpcRequest) -> Option<[u8; 32]> {
    use sha2::Digest as _;
    if !matches!(req.frame(), super::gateway_caller::Frame::Framed { .. }) {
        return None;
    }
    Some(sha2::Sha256::digest(&req.0.payload[8..]).into())
}

/// One verified frame: whom it was verified as from, until when it may be matched, and the provider's answer to it.
pub(crate) struct Entry {
    via: NodeId,
    expires_ms: u64,
    reply: OnceLock<Bytes>,
    note: tokio::sync::Notify,
    waiters: AtomicUsize,
    nonces: papaya::HashSet<u64>,
}

impl Entry {
    /// The provider answered the frame: what every later repeat of it is answered. The first answer stands.
    pub(crate) fn answered(&self, reply: &Bytes) {
        let _ = self.reply.set(reply.clone());
        self.note.notify_waiters();
    }

    async fn wait(&self, within_ms: u64) -> Option<Bytes> {
        let deadline = mycelium_core::sim_seam::mono_instant() + Duration::from_millis(within_ms);
        loop {
            let noted = self.note.notified();
            tokio::pin!(noted);
            noted.as_mut().enable();
            if let Some(reply) = self.reply.get() {
                return Some(reply.clone());
            }
            let left = deadline.saturating_duration_since(mycelium_core::sim_seam::mono_instant());
            if left.is_zero() {
                return None;
            }
            tokio::select! {
                _ = noted => {}
                _ = mycelium_core::sim_seam::sleep_ms("authority/exact-repeat-joined", left.as_millis() as u64) => {}
            }
        }
    }
}

/// The verified frames one receiver remembers, and what it did with their repeats.
#[derive(Default)]
pub(crate) struct ExactRepeats {
    entries: papaya::HashMap<[u8; 32], Arc<Entry>>,
    /// Entries in `entries`, reserved before each insert: the cap's atomic half.
    count: AtomicUsize,
    /// When the last sweep of expired entries ran (`hlc.decision_now_ms()`): at most one a second.
    last_sweep_ms: AtomicU64,
    /// Exact repeats answered from the provider's own answer, given or joined, with no verify and no new work.
    pub(crate) answered: AtomicU64,
    /// Exact repeats matched and dropped unanswered: from a sender other than the envelope's `via`, from a removed
    /// member, past the waiters' cap, or with no answer to give within [`JOIN_WAIT_MS`].
    pub(crate) unanswered: AtomicU64,
    /// Verified frames not remembered because the set was full.
    pub(crate) full: AtomicU64,
}

impl ExactRepeats {
    /// **Before the receive boundary:** is `req` an exact repeat of a frame this receiver verified? `true` — it was
    /// handled here (answered, joined, or dropped, each counted) and must not be verified or yielded. `false` — take
    /// the full path.
    pub(crate) fn take_repeat(self: &Arc<Self>, ctx: &Arc<TaskCtx>, req: &RpcRequest) -> bool {
        let Some(k) = key(req) else { return false };
        let Some(entry) = self.entries.pin().get(&k).cloned() else { return false };
        let now = ctx.hlc.decision_now_ms();
        if now > entry.expires_ms {
            // Past the replay window: forget it; the full path refuses the frame as stale.
            if matches!(self.entries.pin().remove_if(&k, |_, v| Arc::ptr_eq(v, &entry)), Ok(Some(_))) {
                self.count.fetch_sub(1, Ordering::AcqRel);
            }
            return false;
        }
        let nonce = req.nonce();
        if entry.nonces.pin().contains(&nonce) {
            // The second copy of one send — the lane's twin — as the replay window would have counted it.
            ctx.control_lane.stats.late_duplicates.fetch_add(1, Ordering::Relaxed);
            return true;
        }
        if req.sender() != &entry.via || ctx.removed.is_node_removed(req.sender()) {
            self.drop_unanswered();
            return true;
        }
        if entry.nonces.len() < MAX_NONCES_PER_ENTRY {
            entry.nonces.pin().insert(nonce);
        }
        if let Some(reply) = entry.reply.get() {
            self.note_answered();
            super::rpc::rpc_respond_ctx(ctx, req, reply.clone());
            return true;
        }
        if entry.waiters.fetch_add(1, Ordering::AcqRel) >= MAX_WAITERS_PER_ENTRY {
            entry.waiters.fetch_sub(1, Ordering::AcqRel);
            self.drop_unanswered();
            return true;
        }
        let (ctx, req, repeats) = (Arc::clone(ctx), req.clone(), Arc::clone(self));
        tokio::spawn(async move {
            let reply = entry.wait(JOIN_WAIT_MS).await;
            entry.waiters.fetch_sub(1, Ordering::AcqRel);
            match reply {
                Some(reply) => {
                    repeats.note_answered();
                    super::rpc::rpc_respond_ctx(&ctx, &req, reply);
                }
                None => repeats.drop_unanswered(),
            }
        });
        true
    }

    /// **After the receive boundary verified `req` as `caller`:** remember its frame, so a repeat of it is answered
    /// from this answer. `None` for a frame not signed, or not remembered (the set full).
    pub(crate) fn remember(&self, ctx: &TaskCtx, req: &RpcRequest, caller: &GatewayCaller) -> Option<Arc<Entry>> {
        if !matches!(caller.attestation, CallerAttestation::Signed { .. }) {
            return None;
        }
        let k = key(req)?;
        let now = ctx.hlc.decision_now_ms();
        if !self.reserve(now) {
            self.full.fetch_add(1, Ordering::Relaxed);
            return None;
        }
        let entry = Arc::new(Entry {
            via: caller.via.clone(),
            expires_ms: caller.issued_at_ms.saturating_add(super::gateway_caller::CALLER_CONTEXT_MAX_AGE_MS).saturating_add(ctx.config.max_clock_drift_ms),
            reply: OnceLock::new(),
            note: tokio::sync::Notify::new(),
            waiters: AtomicUsize::new(0),
            nonces: papaya::HashSet::new(),
        });
        entry.nonces.pin().insert(req.nonce());
        match self.entries.pin().try_insert(k, Arc::clone(&entry)) {
            Ok(_) => Some(entry),
            Err(_) => {
                // Verified twice: a frame the window forgot and admitted again. The entry already there keeps it.
                self.count.fetch_sub(1, Ordering::AcqRel);
                None
            }
        }
    }

    /// Take one place in the set, sweeping out expired entries — at most once a second — when it is full.
    fn reserve(&self, now: u64) -> bool {
        let take = || self.count.fetch_update(Ordering::AcqRel, Ordering::Acquire, |n| (n < MAX_EXACT_REPEATS).then_some(n + 1)).is_ok();
        if take() {
            return true;
        }
        let last = self.last_sweep_ms.load(Ordering::Relaxed);
        if now.saturating_sub(last) >= 1_000 && self.last_sweep_ms.compare_exchange(last, now, Ordering::AcqRel, Ordering::Relaxed).is_ok() {
            let expired: Vec<([u8; 32], Arc<Entry>)> =
                self.entries.pin().iter().filter(|(_, v)| now > v.expires_ms).map(|(k, v)| (*k, Arc::clone(v))).collect();
            for (k, seen) in expired {
                if matches!(self.entries.pin().remove_if(&k, |_, v| Arc::ptr_eq(v, &seen)), Ok(Some(_))) {
                    self.count.fetch_sub(1, Ordering::AcqRel);
                }
            }
        }
        take()
    }

    fn note_answered(&self) {
        self.answered.fetch_add(1, Ordering::Relaxed);
        #[cfg(feature = "metrics")]
        metrics::counter!("mycelium_provider_call_cancel_exact_repeats_total", "outcome" => "answered").increment(1);
    }

    fn drop_unanswered(&self) {
        self.unanswered.fetch_add(1, Ordering::Relaxed);
        #[cfg(feature = "metrics")]
        metrics::counter!("mycelium_provider_call_cancel_exact_repeats_total", "outcome" => "unanswered").increment(1);
    }
}
