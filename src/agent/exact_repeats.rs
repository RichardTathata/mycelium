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
//! - **Only a frame the cancel's own check accepted is remembered** (#869's review, M1): the receive boundary
//!   prepares the entry, and `call_cancel::serve` puts it in the set only once `admit` accepted the request, so a
//!   member's signed junk that `admit` refuses occupies nothing.
//! - A match is answered only to the envelope's own `via` — the sender it was verified as — and never to a removed
//!   member (closure plan C5); otherwise it is dropped unanswered and counted, before anything else is read (M3). The
//!   answer goes by the shared path only, as a receive-boundary refusal does: the lane carries a reply only for a
//!   request verified at its boundary.
//! - **A repeat is answered the first answer**, even if the provider's state has since moved on (a stop recorded after
//!   it): it is a copy of the same question, and the answer matters only where the first one was lost.
//! - **No correlation nonce is answered twice** (M2): the second copy of one send (the lane's twin, same nonce) is a
//!   late duplicate, as before — dropped, counted `control_late_duplicates`. An entry keeps at most
//!   [`MAX_NONCES_PER_ENTRY`] nonces; past that an unseen nonce is dropped unanswered and counted, so a replayer cannot
//!   draw unbounded replies.
//! - **An answer that never comes leaves nothing to wait on** (S1): the lead request carries a guard; dropped with no
//!   answer given (its task panicked, the loop shut down), the entry is marked abandoned and its waiters are woken and
//!   dropped. The next exact repeat is then **promoted** — it skips the receive boundary's verify, whose replay window
//!   has already admitted those bytes and would drop them, and takes the lead's path from there: the provider's check
//!   (closure plan C3, and the admission it holds, C4) and the serve loop — so it is processed and answered, as a
//!   re-signed re-send would be.
//! - An entry expires with the replay window — when its envelope's issue time falls past
//!   [`CALLER_CONTEXT_MAX_AGE_MS`](super::gateway_caller::CALLER_CONTEXT_MAX_AGE_MS) + the drift bound, the point at
//!   which `verify` would refuse the frame as stale — and the set holds at most [`MAX_EXACT_REPEATS`]. **At the cap**
//!   a frame is not remembered (counted `full`), and a repeat of it takes the full path, where the replay window drops
//!   it unanswered: the provider behaves as an older provider does — a re-send covers a lost send but not a lost
//!   answer, the receipt then `DeliveryUnknown`, never a negative, and the KV carries the revocation.
//!
//! **No lock:** a `papaya` map, atomics, and a `OnceLock` per entry.

use std::sync::atomic::{AtomicBool, AtomicU64, AtomicUsize, Ordering};
use std::sync::{Arc, OnceLock};

use bytes::Bytes;

use super::gateway_caller::{CallerAttestation, GatewayCaller};
use super::rpc::RpcRequest;
use super::TaskCtx;
use crate::node_id::NodeId;

/// The most verified frames a receiver remembers at once.
pub(crate) const MAX_EXACT_REPEATS: usize = 16_384;

/// The most repeats that wait at once on one answer still in progress; past it a repeat is dropped unanswered.
const MAX_WAITERS_PER_ENTRY: usize = 8;

/// The most correlation nonces an entry keeps; past it an unseen nonce is dropped unanswered (#869's review, M2).
pub(crate) const MAX_NONCES_PER_ENTRY: usize = 32;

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
    /// Its lead request was dropped with no answer given (S1).
    abandoned: AtomicBool,
    note: tokio::sync::Notify,
    waiters: AtomicUsize,
    nonces: papaya::HashSet<u64>,
    /// Places taken in `nonces`, reserved before each insert: the cap's atomic half.
    nonce_count: AtomicUsize,
}

impl Entry {
    fn new(via: NodeId, expires_ms: u64, nonce: u64) -> Arc<Self> {
        let e = Arc::new(Self {
            via,
            expires_ms,
            reply: OnceLock::new(),
            abandoned: AtomicBool::new(false),
            note: tokio::sync::Notify::new(),
            waiters: AtomicUsize::new(0),
            nonces: papaya::HashSet::new(),
            nonce_count: AtomicUsize::new(1),
        });
        e.nonces.pin().insert(nonce);
        e
    }

    /// The provider answered the frame: what every later repeat of it is answered. The first answer stands.
    fn answered(&self, reply: &Bytes) {
        let _ = self.reply.set(reply.clone());
        self.note.notify_waiters();
    }

    fn abandon(&self) {
        if self.reply.get().is_none() {
            self.abandoned.store(true, Ordering::SeqCst);
            self.note.notify_waiters();
        }
    }

    /// The answer, waiting up to `within_ms`; `None` past it, or at once if the lead was abandoned.
    async fn wait(&self, within_ms: u64) -> Option<Bytes> {
        let mut deadline = mycelium_core::sim_seam::deadline_ms("authority/exact-repeat-joined", within_ms);
        loop {
            let noted = self.note.notified();
            tokio::pin!(noted);
            noted.as_mut().enable();
            if let Some(reply) = self.reply.get() {
                return Some(reply.clone());
            }
            if self.abandoned.load(Ordering::SeqCst) {
                return None;
            }
            deadline.unless(noted).await?;
        }
    }
}

/// **The lead request's hold on its entry** (S1), carried in the request (`rpc::Held`): the first reply to the request
/// is recorded as the frame's answer, and when its last copy drops with no answer given the entry is abandoned.
pub(crate) struct Lead {
    entry: Arc<Entry>,
    key: [u8; 32],
    /// In the set: put there once `admit` accepted the request (M1), or when a repeat was promoted.
    inserted: AtomicBool,
}

impl Lead {
    /// A reply to the lead request: the frame's answer.
    pub(crate) fn answered(&self, reply: &Bytes) {
        self.entry.answered(reply);
    }
}

impl Drop for Lead {
    fn drop(&mut self) {
        self.entry.abandon();
    }
}

/// What the lookup did with a request.
pub(crate) enum Repeat {
    /// Not an exact repeat of a remembered frame: take the full path.
    Miss,
    /// An exact repeat, answered, joined or dropped here (each counted): neither verify nor yield it.
    Handled,
    /// An exact repeat of a frame whose lead was abandoned: yield it as the new lead, without the receive boundary.
    Promoted(Arc<Lead>),
}

/// The verified frames one receiver remembers, and what it did with their repeats.
#[derive(Default)]
pub(crate) struct ExactRepeats {
    entries: papaya::HashMap<[u8; 32], Arc<Entry>>,
    /// Entries in `entries`, reserved before each insert: the cap's atomic half.
    count: AtomicUsize,
    /// When the last sweep of expired entries ran, by the monotonic clock: at most one a second, whatever the wall clock does.
    last_sweep_ms: AtomicU64,
    /// Exact repeats answered from the provider's own answer, given or joined, with no verify and no new work.
    pub(crate) answered: AtomicU64,
    /// Exact repeats matched and dropped unanswered: from a sender other than the envelope's `via`, from a removed
    /// member, with an unseen nonce past [`MAX_NONCES_PER_ENTRY`], past the waiters' cap, with no answer to give
    /// within [`JOIN_WAIT_MS`], or waiting on a lead that was abandoned.
    pub(crate) unanswered: AtomicU64,
    /// Exact repeats of an abandoned lead, promoted to be processed afresh (S1).
    pub(crate) promoted: AtomicU64,
    /// Accepted frames not remembered because the set was full.
    pub(crate) full: AtomicU64,
}

impl ExactRepeats {
    /// **Before the receive boundary:** is `req` an exact repeat of a frame this receiver remembers?
    pub(crate) fn take_repeat(self: &Arc<Self>, ctx: &Arc<TaskCtx>, req: &RpcRequest) -> Repeat {
        let Some(k) = key(req) else { return Repeat::Miss };
        let Some(entry) = self.entries.pin().get(&k).cloned() else { return Repeat::Miss };
        if ctx.hlc.moment().back(1).may_forget(entry.expires_ms) {
            // Past the replay window: forget it; the full path refuses the frame as stale.
            if matches!(self.entries.pin().remove_if(&k, |_, v| Arc::ptr_eq(v, &entry)), Ok(Some(_))) {
                self.count.fetch_sub(1, Ordering::AcqRel);
            }
            return Repeat::Miss;
        }
        // M3: whom it is from, before anything else is read.
        if req.sender() != &entry.via || ctx.removed.is_node_removed(req.sender()) {
            self.drop_unanswered();
            return Repeat::Handled;
        }
        let nonce = req.nonce();
        if entry.abandoned.load(Ordering::SeqCst) {
            // S1: the lead was dropped unanswered; this copy is processed afresh, as the new lead. The replacement is
            // decided on the closure's arguments alone (retry-safe). If the entry is no longer this one — an expiry
            // sweep removed it between the read and the swap — the copy is dropped unanswered and counted.
            let fresh = Entry::new(entry.via.clone(), entry.expires_ms, nonce);
            let replaced = matches!(
                self.entries.pin().compute(k, |cur| match cur {
                    Some((_, v)) if Arc::ptr_eq(v, &entry) => papaya::Operation::Insert(Arc::clone(&fresh)),
                    _ => papaya::Operation::Abort(()),
                }),
                papaya::Compute::Updated { .. }
            );
            if replaced {
                self.promoted.fetch_add(1, Ordering::Relaxed);
                #[cfg(feature = "metrics")]
                metrics::counter!("mycelium_provider_call_cancel_exact_repeats_total", "outcome" => "promoted").increment(1);
                return Repeat::Promoted(Arc::new(Lead { entry: fresh, key: k, inserted: AtomicBool::new(true) }));
            }
            self.drop_unanswered();
            return Repeat::Handled;
        }
        // M2: no nonce answered twice, and no more than the cap answered at all.
        if entry.nonces.pin().contains(&nonce) {
            // The second copy of one send — the lane's twin — as the replay window would have counted it.
            ctx.control_lane.stats.late_duplicates.fetch_add(1, Ordering::Relaxed);
            return Repeat::Handled;
        }
        if entry.nonce_count.fetch_update(Ordering::AcqRel, Ordering::Acquire, |n| (n < MAX_NONCES_PER_ENTRY).then_some(n + 1)).is_err() {
            self.drop_unanswered();
            return Repeat::Handled;
        }
        if !entry.nonces.pin().insert(nonce) {
            ctx.control_lane.stats.late_duplicates.fetch_add(1, Ordering::Relaxed);
            return Repeat::Handled;
        }
        if let Some(reply) = entry.reply.get() {
            self.note_answered();
            super::rpc::rpc_respond_ctx(ctx, req, reply.clone());
            return Repeat::Handled;
        }
        if entry.waiters.fetch_add(1, Ordering::AcqRel) >= MAX_WAITERS_PER_ENTRY {
            entry.waiters.fetch_sub(1, Ordering::AcqRel);
            self.drop_unanswered();
            return Repeat::Handled;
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
        Repeat::Handled
    }

    /// **After the receive boundary verified `req` as `caller`:** the lead's hold on a new entry, not yet in the set.
    /// `None` for a frame not signed.
    pub(crate) fn prepare(&self, ctx: &TaskCtx, req: &RpcRequest, caller: &GatewayCaller) -> Option<Arc<Lead>> {
        if !matches!(caller.attestation, CallerAttestation::Signed { .. }) {
            return None;
        }
        let k = key(req)?;
        let expires_ms = caller.issued_at_ms.saturating_add(super::gateway_caller::CALLER_CONTEXT_MAX_AGE_MS).saturating_add(ctx.config.max_clock_drift_ms);
        Some(Arc::new(Lead { entry: Entry::new(caller.via.clone(), expires_ms, req.nonce()), key: k, inserted: AtomicBool::new(false) }))
    }

    /// **Once the cancel's own check accepted `lead`'s request** (M1): remember its frame, so a repeat of it is
    /// answered from its answer. Not remembered — counted — when the set is full.
    pub(crate) fn remember(&self, ctx: &TaskCtx, lead: &Lead) {
        if lead.inserted.swap(true, Ordering::AcqRel) {
            return;
        }
        if !self.reserve(ctx.hlc.moment()) {
            self.full.fetch_add(1, Ordering::Relaxed);
            return;
        }
        if self.entries.pin().try_insert(lead.key, Arc::clone(&lead.entry)).is_err() {
            // Remembered already: a frame the window forgot and admitted again. The entry there keeps it.
            self.count.fetch_sub(1, Ordering::AcqRel);
        }
    }

    /// Take one place in the set, sweeping out expired entries — at most once a second — when it is full.
    fn reserve(&self, now: impl Into<crate::mandate::Moment>) -> bool {
        let moment = now.into();
        let now = mycelium_core::sim_seam::mono_now_ns() / 1_000_000;
        let take = || self.count.fetch_update(Ordering::AcqRel, Ordering::Acquire, |n| (n < MAX_EXACT_REPEATS).then_some(n + 1)).is_ok();
        if take() {
            return true;
        }
        let last = self.last_sweep_ms.load(Ordering::Relaxed);
        if now.saturating_sub(last) >= 1_000 && self.last_sweep_ms.compare_exchange(last, now, Ordering::AcqRel, Ordering::Relaxed).is_ok() {
            let expired: Vec<([u8; 32], Arc<Entry>)> =
                self.entries.pin().iter().filter(|(_, v)| moment.back(1).may_forget(v.expires_ms)).map(|(k, v)| (*k, Arc::clone(v))).collect();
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

    /// How many frames the set holds.
    #[cfg_attr(not(feature = "compliance"), allow(dead_code))] // read by `call_cancel_tests`
    #[cfg(test)]
    pub(crate) fn held(&self) -> usize {
        self.count.load(Ordering::Acquire)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// **A full set is swept again after the wall clock went back**: the sweep's own pace is not the wall clock's. Seen failing with the pace kept by the
    /// time that decides ends: no sweep until that came back to where it had been.
    #[test]
    fn a_full_set_is_swept_also_after_the_clock_went_back() {
        const T: u64 = 1_800_000_000_000;
        let set = ExactRepeats::default();
        let full_of_one_that_is_over = |key: u8| {
            set.entries.pin().insert([key; 32], Entry::new(NodeId::new("127.0.0.1", 1).unwrap(), T - 1, 0));
            set.count.store(MAX_EXACT_REPEATS, Ordering::Release);
        };
        full_of_one_that_is_over(1);
        assert!(set.reserve(T + 86_400_000), "a day ahead");
        full_of_one_that_is_over(2);
        assert!(!set.reserve(T), "at most once a second");
        std::thread::sleep(std::time::Duration::from_millis(1_050));
        assert!(set.reserve(T), "and back");
    }
}
