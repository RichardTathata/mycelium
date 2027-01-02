//! **Cancelling a call** (identity-and-lifecycle I4, PR 3): the cancel-forward, the cancel receipt, and the door's
//! handle on a call it dispatched.
//!
//! # Who promises what
//!
//! A cancel crosses three agents, and each answers only for itself:
//!
//! - **The gateway** promises what it did: it revoked the call's term — signed the revoking checkpoint and applied it to
//!   its own authority ([`call_issuer::begin_revoke`](super::call_issuer::begin_revoke)) — **forwarded it to the
//!   provider at once**, and recorded it on disk ([`call_issuer::finish_revoke`](super::call_issuer::finish_revoke)).
//!   The revocation is its own signed act, true when signed, so the forward does not wait for the disk; only the
//!   acknowledgement does (§9 O10, the maintainer's decision of 2026-11-20). A [`CancelReceipt`] exists only once the
//!   revocation is on disk; a revoke the disk refused is [`CancelRefusal::NotDurable`] — **the forward was still
//!   sent**, so the call may have been stopped, and the caller is told the stop is held in memory only.
//! - **The provider** promises its own stop. It holds the revocation (so the term is refused if the call reaches it
//!   later), asks the work registered under the term to stop (its sweep), and answers what it saw: a stop is
//!   [`CancelClass::Stopped`] only where the agent doing the work promised to stop — the door drops the handler's
//!   future, or an `rpc_rx` receiver declared it races the lapse — and that work has ended. Work handed to an agent
//!   that made no such promise is [`CancelClass::Unbounded`]: asked to stop, its end not the provider's to confirm.
//! - **The receipt names its rung and nothing above it** (the receipts ADR, `docs/design/contracts-receipts.md`):
//!   no answer in time is [`CancelClass::DeliveryUnknown`], never a negative — the revocation is recorded and
//!   reaches the provider by the KV as well — and a gateway that does not know where the call went (it restarted without
//!   its journal of calls, [`call_journal`](super::call_journal)) says [`CancelClass::NotForwarded`].
//!
//! # What a caller of `cancel_call` is answered (§9 O10)
//!
//! The forward and the durable write run together; the answer waits for both.
//!
//! | The durable write | The forward | The answer |
//! |---|---|---|
//! | on disk | answered | `Ok(CancelReceipt)`, the provider's class |
//! | on disk | no answer in [`CANCEL_FORWARD_TIMEOUT_MS`], or not sent (no target known) | `Ok(CancelReceipt)`, `DeliveryUnknown` or `NotForwarded` — the KV carries it |
//! | refused | answered, or not | `Err(CancelRefusal::NotDurableForwarded { class, .. })`: the provider's class beside the refusal (#821's review, F2); call again to write it (idempotent, the forward sent again) |
//! | the gateway crashes before it returns | sent, perhaps answered | **no answer at all**: the revocation is on no disk after the restart, and the provider holds it in memory only (D-4) — after a provider restart the call, re-presented inside its window, is admitted |
//!
//! A door ([`begin_door_cancel`]) forwards on a task of its own at once. **Its answer is bounded** (§9 O17, the
//! maintainer's decision of 2026-12-17): the durable write runs on a task of its own and is never dropped by the bound —
//! it is synced, applied and gossiped as an unbounded one is — while the door answers what it knows when the bound
//! ([`cancel_answer_bound_ms`], `cancel_answer_timeout_ms`) falls. `/a2a` `tasks/cancel` waits up to the bound, counted
//! from the request's arrival, and answers from the record — or, past the bound, the task as it stands marked
//! `metadata.mycelium.cancel = "delivery_unknown"` (a result, never a negative: the receipts ADR's rule 3); a repeat
//! cancel joins the write in flight ([`CallSink::door_write`]). `/mcp` `notifications/cancelled` answers `202` at once
//! (MCP's notification has no answer; a write the disk refuses is logged). The dispatch-side revokes — a call cancelled
//! before it was sent, a call not sent — answer within the same bound ([`revoke_within_bound`]). `cancel_call` (the
//! table above) is not bounded: its receipt exists only once the revocation is on disk.
//!
//! # The cancel-forward
//!
//! The primary cancel path (the maintainer's decision on #775's review, H1): the gateway sends the revoking
//! checkpoint **to the provider the call went to**, as an RPC of kind [`CANCEL_RPC_KIND`], so a member that rewrites
//! the `call/…/checkpoint` key in the KV cannot deny it. The KV copy stays the fallback, and the record a restarted
//! or later-admitting provider reads.
//!
//! The kind is the substrate's (`sys.`): the gateway's raw routes refuse it for every token, sent, served or observed
//! (`SUBSTRATE_KINDS`). It is **not** a protected kind — the provider's preflight (`ae_decide`) and the exchanged
//! token do not apply to a gateway's cancel (#766's M5). The provider accepts it only **from the term's issuing
//! gateway**: the request must come in an envelope its sender signed as itself, and that sender must be the
//! checkpoint's authority; otherwise it is refused `cancel_not_from_issuer` and nothing moves.
//!
//! # The doors
//!
//! A door that dispatches a call holds a [`CallSink`] for it ([`CALL_SINK`], a task-local the dispatch reads): the
//! dispatch fills in the term it minted, and the door's cancel reads it. A cancel that arrives before the mint sets
//! the sink's flag, and the dispatch — which checks it once its records are on disk — revokes the term and does not
//! send the call (`cancelled_before_sent`). MCP `notifications/cancelled` finds the sink in a bounded table keyed by
//! `(principal, MCP session, request id)`; A2A `tasks/cancel` finds it on the task.

use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};
use std::sync::{Arc, OnceLock};
use std::time::Duration;

use bytes::Bytes;
use serde_json::{json, Value};

use super::call_journal::CallHandle;
use super::gateway_authority::CallRevocationHeld;
use super::gateway_caller::node_principal;
use super::TaskCtx;
use crate::mandate::authority::SignedRevocationCheckpoint;
use crate::mandate::PrincipalId;
use crate::node_id::NodeId;

/// The cancel-forward's RPC kind: the substrate's, refused at every gateway door.
pub(crate) const CANCEL_RPC_KIND: &str = "sys.call-cancel.v1";

/// How long a provider waits, after it asked the work under a term to stop, for that work to end before it answers
/// [`CancelClass::StopRequested`] instead of [`CancelClass::Stopped`]: the grace a declared receiver has to answer
/// after a lapse ([`LAPSE_ANSWER_GRACE_MS`](super::provider_enforcement::LAPSE_ANSWER_GRACE_MS)).
pub const CANCEL_CONFIRM_WAIT_MS: u64 = super::provider_enforcement::LAPSE_ANSWER_GRACE_MS;

/// How long the gateway waits for the provider's answer to a cancel-forward before the receipt says
/// [`CancelClass::DeliveryUnknown`]: the provider's wait and room for the round trip. Each attempt waits as long for its
/// own answer.
pub const CANCEL_FORWARD_TIMEOUT_MS: u64 = 5_000;

/// **How long a cancel door waits for its own record before it answers** (§9 O17): `cancel_answer_timeout_ms`,
/// default 5 000 ms.
pub(crate) fn cancel_answer_bound_ms(ctx: &TaskCtx) -> u64 {
    #[cfg(test)]
    if let Some(ms) = test_hooks::CANCEL_BOUND_MS.pin().get(&ctx.node_id.to_string()) {
        return *ms;
    }
    ctx.config.cancel_answer_timeout_ms
}

/// The label of the A2A task metadata an answer given at the bound carries: `metadata.mycelium.cancel`.
#[cfg(feature = "a2a")]
pub(crate) const DELIVERY_UNKNOWN: &str = "delivery_unknown";

/// **How an `/a2a` cancel's write ended** (§9 O17), what each of its waiters answers from.
#[cfg(feature = "a2a")]
#[derive(Clone, Debug)]
pub(crate) enum DoorSettled {
    /// The record says how it ended: the answer is read from it (`canceled`, `-32002`, `-32001`), and a record still
    /// pending is answered `-32603` with this text — the `NotDurable` shape, **only for a write the disk refused**.
    Record(Arc<str>),
    /// As `Record`, and where the record is still pending the answer carries `data.reason` `cancel_not_standing`: the cancel is made, and
    /// another member writes over it in the KV ([`CancelRefusal::NotStanding`]).
    NotStanding(Arc<str>),
    /// The outcome is not known here — the provider's answer to the forward was lost or forgotten, or the write's task
    /// ended without an answer (a panic, an abort): answered as at the bound, delivery-unknown, never the `NotDurable`
    /// shape (the lead's decision M1 on #1028's review, 2026-12-17, delegated: a timeout or an unknown is never a
    /// negative).
    Unknown,
}

/// **One `/a2a` cancel's durable write and decision, running on a task of its own** (§9 O17). Every cancel of the call
/// waits on it up to its own bound; a repeat cancel joins it ([`CallSink::door_write`]) and starts no second write.
/// Settled with a [`DoorSettled`]; the answer itself is read from the task's record, so each waiter answers in its own
/// generation and two waiters agree.
#[cfg(feature = "a2a")]
#[derive(Default, Debug)]
pub(crate) struct DoorWrite {
    settled: OnceLock<DoorSettled>,
    note: tokio::sync::Notify,
}

#[cfg(feature = "a2a")]
impl DoorWrite {
    fn settle(&self, settled: DoorSettled) {
        let _ = self.settled.set(settled);
        self.note.notify_waiters();
    }

    /// How the write ended, waiting no later than `deadline` for it; `None` at the deadline.
    pub(crate) async fn settled_by(&self, deadline: &mut mycelium_core::sim_seam::Deadline) -> Option<DoorSettled> {
        loop {
            let noted = self.note.notified();
            tokio::pin!(noted);
            noted.as_mut().enable();
            if let Some(settled) = self.settled.get() {
                return Some(settled.clone());
            }
            deadline.unless(noted).await?;
        }
    }
}

/// **The end of a [`DoorWrite`]'s task**, on every exit — a panic or an abort included: the write leaves its call's
/// slot, so a later cancel starts afresh, and then is settled — [`DoorSettled::Unknown`] unless the task said how it
/// ended — so no waiter is left to its bound by a write that ended.
#[cfg(feature = "a2a")]
pub(crate) struct DoorWriteEnd {
    sink: Arc<CallSink>,
    write: Arc<DoorWrite>,
    settled: Option<DoorSettled>,
}

#[cfg(feature = "a2a")]
impl DoorWriteEnd {
    pub(crate) fn new(sink: Arc<CallSink>, write: Arc<DoorWrite>) -> Self {
        Self { sink, write, settled: None }
    }

    /// The write ended so; it settles when `self` drops.
    pub(crate) fn finish(mut self, settled: DoorSettled) {
        self.settled = Some(settled);
    }
}

#[cfg(feature = "a2a")]
impl Drop for DoorWriteEnd {
    fn drop(&mut self) {
        // Out of the slot before it settles: a cancel that sees it settled finds the slot free and writes afresh.
        let _ = self.sink.door_write.pin().remove_if(&(), |_, w| Arc::ptr_eq(w, &self.write));
        self.write.settle(self.settled.take().unwrap_or(DoorSettled::Unknown));
    }
}

/// **The first gap before an unanswered cancel-forward is sent again** (§9 O13, the maintainer's decision of
/// 2026-11-22; §9 O14, the decision of 2026-11-30): 500 ms, and each gap after it twice the last, to
/// [`CANCEL_FORWARD_RETRY_CAP_MS`] ([`retry_delay_ms`]). Attempts leave at 0, 0.5, 1.5 and 3.5 s: **three inside
/// *F* = 2 s** (bound 1; four before O14) and four while the receipt waits ([`CANCEL_FORWARD_TIMEOUT_MS`]; ten before).
/// Short enough that a send lost on a full outbound queue is replaced inside bound 1; long enough that a provider
/// answering in the ordinary tens of milliseconds is never sent a second. The gateway paces its own re-sends: it does
/// not stop re-sending on a belief about the provider (O14's rejected option).
pub const CANCEL_FORWARD_RETRY_MS: u64 = 500;

/// The longest gap between two attempts: the order of the KV's anti-entropy interval, which carries the same
/// revocation.
pub const CANCEL_FORWARD_RETRY_CAP_MS: u64 = 30_000;

/// **The most attempts one cancel-forward makes**, the first among them: the sixteenth leaves about 301.5 s after the
/// first — past the default 300 s call window, no further than one more cap (24 before O14, on the flat 500 ms
/// schedule). A forward stops sooner on an answer, at the call's window, or at shutdown.
pub const MAX_CANCEL_FORWARD_ATTEMPTS: u32 = 16;

/// **When a forward signs its envelope again** (§9 O14): it signs the envelope once and re-sends those bytes, so the
/// provider answers an exact repeat from its own answer without verifying it; the envelope is signed afresh once it is
/// this old. The provider refuses an envelope older than
/// [`CALLER_CONTEXT_MAX_AGE_MS`](super::gateway_caller::CALLER_CONTEXT_MAX_AGE_MS) (300 s, plus its drift bound); the
/// margin is one cap gap ([`CANCEL_FORWARD_RETRY_CAP_MS`], 30 s), so an attempt never carries an envelope older than
/// 270 s — fresh through its own [`CANCEL_FORWARD_TIMEOUT_MS`] wait with 25 s for transit and a provider's clock
/// running ahead — and a forward re-signs at most once per cap gap. A call window up to `GRANT_TTL_CAP_SECS` (3 600 s)
/// is outlived by the attempt bound before it, so a forward signs at most twice.
pub const CANCEL_FORWARD_RESIGN_AFTER_MS: u64 = super::gateway_caller::CALLER_CONTEXT_MAX_AGE_MS - CANCEL_FORWARD_RETRY_CAP_MS;

/// How many cancel-forwards a provider waits on at once. Past it, an answer is given at once, from what the sweep
/// left running ([`CancelClass::StopRequested`] where something still runs).
const MAX_CONFIRM_WAITS: usize = 64;

/// The most calls the gateway's `/mcp` door holds a cancel handle for at once (the plan's bounded id → term table).
pub const MAX_MCP_CANCEL_ENTRIES: usize = 65_536;

/// **A cancel's receipt** (identity-and-lifecycle I4; the maintainer's decision Q2 of 2026-11-12): the term the gateway
/// revoked, and what the provider answered, or why there is no answer. A receipt is returned only once the gateway
/// has recorded the revocation on disk — that is the rung below every class here. The forward is sent before that
/// rung is reached (§9 O10), so a class says what the provider answered whether or not the disk then took it; without
/// the disk there is no receipt (`CancelRefusal::NotDurable`).
#[non_exhaustive]
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct CancelReceipt {
    /// The call's term, `c{n}`.
    pub term: String,
    /// What the provider answered for its own stop, or why it did not.
    pub class: CancelClass,
}

/// What a cancel reached, by rung — each the promise of the agent that answered, and nothing above it.
#[non_exhaustive]
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum CancelClass {
    /// The provider holds the revocation; work under the term was running there at a door whose agent promised to
    /// stop, the provider asked it to stop, and that work **has ended**, with its stop record. The rung is "the work
    /// promised to stop and has ended", not "the stop ended it": work that finished on its own just after the request
    /// is recorded the same way (a `WorkGuard` dropped after its cancel; #799's review, L4), so the requester may
    /// still have the call's result. At the SDK serve stream it is recorded only on the subscriber's own confirmation
    /// (`rpc/respond` `"stopped": true`, I4's PR 3b): the subscriber's word, never the node's inference.
    Stopped,
    /// The provider holds the revocation and asked the work under the term to stop; that work had not ended when it
    /// answered ([`CANCEL_CONFIRM_WAIT_MS`]). A stop asked for, not a stop seen: also when the work's end comes in the instant that
    /// wait runs out.
    StopRequested,
    /// The provider holds the revocation and asked the work to stop, and the agent doing it made **no promise to
    /// stop** — a door that forwards or streams the call, a component that is never interrupted. The provider cannot
    /// confirm its end: the class's drain is unbounded (`DrainBound::Unbounded`), and the work runs at most to its
    /// mandate's window.
    Unbounded,
    /// The provider holds the revocation; a call under the term was admitted and registered there, nothing runs under
    /// it now, and no stop of it is recorded: it finished on its own. (A stop the revocation in the KV made a moment
    /// before the forward arrived is answered from its stop record — `Stopped`, or `Unbounded` for an unconfirmed
    /// release — while the provider keeps it, among its newest 1 024; past that it answers [`Forgotten`](Self::Forgotten),
    /// #956.) **Read at a gateway only from the first attempt of the term's first forward**: a `not_running` answered
    /// to a cancel repeated after the term was revoked, or to a re-send, is read as `Forgotten` — a provider that
    /// predates `forgotten` answers a stop it no longer keeps this way.
    NotRunning,
    /// **Not known** (#956): the provider holds the revocation and saw a call under the term, nothing runs under it now,
    /// and it no longer keeps what became of it — a stop of it may have aged out of its newest 1 024 stop records, so it
    /// cannot say the call finished on its own. Never a negative and never a completion: at `/a2a` the task is kept and
    /// the cancel answers `-32603`. A gateway also reads a `not_running` this way where it cannot tell it from this — the
    /// answer to a cancel repeated after the term was revoked, or to a re-send of the forward (a provider that predates
    /// `forgotten` answers `not_running` to a stop it has evicted). A gateway that predates it reads `forgotten` as
    /// [`DeliveryUnknown`](Self::DeliveryUnknown).
    Forgotten,
    /// The provider has **not registered** a call under the term, so it cannot say whether one runs (#799's review,
    /// M1). The call has not reached it, or it runs there unregistered: the provider does not enforce (it registers
    /// no work and holds nothing), or a rule that is not cancellable admitted the call with its `call:` slot not
    /// established. Where the provider enforces it holds the revocation, so a call admitted there later under the
    /// term is refused `revoked`; one already running unregistered runs to its end.
    NotRegistered,
    /// The provider could not hold the revocation (its windows are at their cap); a call it admits later under the
    /// term reads the KV record.
    NotHeld,
    /// The provider refused the cancel-forward, by name: `cancel_not_from_issuer`, `malformed`, `not_verified`,
    /// `no_authority`, or a refusal at its receive boundary. The revocation is still recorded and in the KV.
    Refused(String),
    /// No answer within [`CANCEL_FORWARD_TIMEOUT_MS`] — **not a negative**: the forward or its answer may be lost, or
    /// the provider may predate the cancel-forward. The revocation reaches it by the KV, within bound 1.
    DeliveryUnknown,
    /// This gateway does not know which provider the call went to (it restarted since the mint, and has no journal of its
    /// calls), so nothing was forwarded; the revocation reaches the provider by the KV.
    NotForwarded,
}

impl CancelClass {
    /// The stable name: the label of `GET /stats` `call_cancel_receipts` and of
    /// `mycelium_gateway_call_cancel_receipts_total`.
    pub fn label(&self) -> &'static str {
        match self {
            Self::Stopped => "stopped",
            Self::StopRequested => "stop_requested",
            Self::Unbounded => "unbounded",
            Self::NotRunning => "not_running",
            Self::Forgotten => "forgotten",
            Self::NotHeld => "not_held",
            Self::NotRegistered => "not_registered",
            Self::Refused(_) => "refused",
            Self::DeliveryUnknown => "delivery_unknown",
            Self::NotForwarded => "not_forwarded",
        }
    }

    fn from_label(label: &str, reason: Option<&str>) -> Option<Self> {
        Some(match label {
            "stopped" => Self::Stopped,
            "stop_requested" => Self::StopRequested,
            "unbounded" => Self::Unbounded,
            "not_running" => Self::NotRunning,
            "forgotten" => Self::Forgotten,
            "not_held" => Self::NotHeld,
            "not_registered" => Self::NotRegistered,
            "refused" => Self::Refused(reason.unwrap_or("refused").to_string()),
            _ => return None,
        })
    }
}

/// Why a cancel has no receipt. `NoIdentity` and `UnknownTerm`: nothing was revoked and nothing forwarded.
/// `NotDurable`: the revocation was signed and forwarded, and is not on disk.
#[non_exhaustive]
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum CancelRefusal {
    /// This node has no TLS identity to sign the revocation with.
    NoIdentity,
    /// This gateway holds no call of that term in memory, and found no record of its own of one in the KV, where it reads the newest 256 at the
    /// call's revocation keys.
    UnknownTerm,
    /// The revoking checkpoint is not on disk. **It was still forwarded** (§9 O10, the maintainer's decision of
    /// 2026-11-20, reversing the rule that it *"stands in this process only, and is not forwarded"*): the provider the
    /// call went to holds it in memory and may have stopped the call — its answer is counted in
    /// `call_cancel_receipts` — and this gateway's own authority holds it. No restart of either keeps it, and the KV
    /// does not carry it. Called again, the cancel writes it (the same checkpoint) and forwards it again.
    NotDurable(String),
    /// **`cancel_call`'s** refusal when the revoking checkpoint is not on disk (#821's review, F2): as
    /// [`NotDurable`](Self::NotDurable) — forwarded, held in memory only, call again — and with what the provider
    /// answered the forward, so the caller learns whether its call stopped though the cancel is not durable. `class`
    /// is [`CancelClass::NotForwarded`] where this gateway did not know the provider (nothing was sent), and
    /// [`CancelClass::DeliveryUnknown`] where no answer came in time. The doors answer [`NotDurable`](Self::NotDurable):
    /// they forward on a task of their own and do not wait for its answer.
    NotDurableForwarded {
        /// What the provider answered the forward, or why there is no answer.
        class: CancelClass,
        /// Why the disk refused the revoking checkpoint.
        error: String,
    },
    /// The cancel is made, on disk where this node has one, and the gossip KV does not hold it as this gateway wrote it: another member keeps writing
    /// over it, or the store has no room. This gateway writes it again while the call's window stands.
    NotStanding {
        /// It was sent to the call's provider. `false`: this gateway does not know which that is, after a restart without its journal, and the provider
        /// hears of the cancel only once it stands in the KV.
        forwarded: bool,
    },
}

impl std::fmt::Display for CancelRefusal {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            Self::NoIdentity => f.write_str("this gateway has no TLS identity to sign a cancel with"),
            Self::UnknownTerm => f.write_str("this gateway holds no call of that term, and found no record of its own of one"),
            Self::NotDurable(e) => write!(f, "the cancel could not be recorded on disk: it is held in memory only, here and at the provider it was forwarded to: {e}"),
            Self::NotDurableForwarded { class, error } => write!(
                f,
                "the cancel could not be recorded on disk: it is held in memory only, here and at the provider it was forwarded to, which answered {}: {error}",
                class.label()
            ),
            Self::NotStanding { forwarded } => write!(
                f,
                "the cancel is made and {}; the gossip store does not hold it as this node wrote it: another member keeps writing over it, or the store has no room; it is written again while the call's window stands",
                if *forwarded { "was forwarded to the call's provider" } else { "was not forwarded, for this gateway does not know the call's provider, which has not heard of it" }
            ),
        }
    }
}

impl std::error::Error for CancelRefusal {}

impl From<super::call_issuer::RevokeRefusal> for CancelRefusal {
    fn from(r: super::call_issuer::RevokeRefusal) -> Self {
        use super::call_issuer::RevokeRefusal as R;
        match r {
            R::NoIdentity => Self::NoIdentity,
            R::UnknownTerm => Self::UnknownTerm,
            R::NotDurable(e) => Self::NotDurable(e),
            R::NotStanding { forwarded } => Self::NotStanding { forwarded },
        }
    }
}

// ── the gateway's half ──────────────────────────────────────────────────────────────────────────────────────────

/// **Cancel the call of `term`**: revoke it, forward the revoking checkpoint to the provider the call went to **and**
/// record it on disk, the two together (§9 O10: the forward does not wait for the disk), and return what the provider
/// answered once both are done — `NotDurable` if the disk refused, the forward sent all the same (the module doc's
/// table). Called again, the revoke is idempotent and the checkpoint is forwarded again — joining the term's forward
/// if it still waits for its receipt (§9 O13, [`forward_once`]).
///
/// **The forward runs on a task of its own** (#821's review, F3), as the doors' does: a caller that drops this future
/// stops neither the forward nor its receipt's count. **Dropping it drops the durable write's wait**: a record the WAL's
/// writer already holds is still written and synced, but it is not applied to the KV or gossiped (the required-sync
/// write applies only once its sync returns to it), so until a restart replays the WAL — or the cancel is asked again,
/// which writes it once more — the revocation reaches the provider only by the forward, and is held there in memory
/// only.
pub(crate) async fn cancel(ctx: &Arc<TaskCtx>, term: &str) -> Result<CancelReceipt, CancelRefusal> {
    let pending = super::call_issuer::begin_revoke(ctx, term)?;
    let (tx, answered) = tokio::sync::oneshot::channel();
    let (ctx2, checkpoint, target, window_end_ms, term2, repeat) = (Arc::clone(ctx), pending.checkpoint.clone(), pending.target.clone(), pending.window_end_ms, term.to_string(), pending.repeat);
    ctx.spawn_task(async move {
        let settle = |class: CancelClass| {
            note_receipt(&ctx2, &class);
            let _ = tx.send(class);
        };
        match target {
            Some(target) => forward_once(&ctx2, &term2, target, &checkpoint, window_end_ms, repeat, settle).await,
            None => settle(CancelClass::NotForwarded),
        }
    });
    let durable = super::call_issuer::finish_revoke(ctx, &pending).await;
    // The forward settles its receipt by `CANCEL_FORWARD_TIMEOUT_MS` (its retries may run on past it); a task gone at
    // shutdown answered nothing.
    let class = answered.await.unwrap_or(CancelClass::DeliveryUnknown);
    match durable {
        Ok(_) => Ok(CancelReceipt { term: term.to_string(), class }),
        Err(super::call_issuer::RevokeRefusal::NotDurable(error)) => Err(CancelRefusal::NotDurableForwarded { class, error }),
        Err(other) => Err(other.into()),
    }
}

/// Count a receipt by its class.
fn note_receipt(ctx: &TaskCtx, class: &CancelClass) {
    let label = class.label();
    ctx.call_issuer.cancel_receipts.pin().update_or_insert(label, |n| n + 1, 1);
    #[cfg(feature = "metrics")]
    metrics::counter!("mycelium_gateway_call_cancel_receipts_total", "class" => label).increment(1);
}

/// How long to wait before the attempt after the `sent`-th (`sent` ≥ 1): [`CANCEL_FORWARD_RETRY_MS`], doubling with
/// each attempt to [`CANCEL_FORWARD_RETRY_CAP_MS`] (§9 O14).
pub(crate) fn retry_delay_ms(sent: u32) -> u64 {
    CANCEL_FORWARD_RETRY_MS.saturating_mul(2u64.saturating_pow(sent.saturating_sub(1))).min(CANCEL_FORWARD_RETRY_CAP_MS)
}

/// Does an envelope signed at `signed_at_ms` need signing again before an attempt at `now_ms`? (§9 O14)
pub(crate) fn needs_resign(signed_at_ms: u64, now_ms: u64, after_ms: u64) -> bool {
    now_ms.saturating_sub(signed_at_ms) >= after_ms
}

/// §9 O13: what this gateway's cancel-forwards did — `GET /stats` `call_cancel_forwards`, and
/// `mycelium_gateway_call_cancel_forward_attempts_total{attempt}` and `mycelium_gateway_call_cancel_forwards_total{outcome}`.
/// The evidence the maintainer's deferred option B (a lane of its own for control signals) is to be decided on.
#[derive(Default)]
pub(crate) struct ForwardStats {
    /// Every cancel-forward request sent, the first of each forward and its re-sends.
    pub(crate) attempts: AtomicU64,
    /// The re-sends among them.
    pub(crate) retries: AtomicU64,
    /// Forwards whose answer came on their first attempt.
    pub(crate) answered_first: AtomicU64,
    /// Forwards whose first answer came on a re-send, before the receipt was settled: the first attempt, or its answer,
    /// was lost or slower than the re-send's.
    pub(crate) answered_on_retry: AtomicU64,
    /// Forwards answered only after their receipt had said `delivery_unknown`: the provider holds the revocation, and
    /// the receipt given stands (a receipt is never revised).
    pub(crate) answered_after_receipt: AtomicU64,
    /// Forwards that ended with no answer at all: at their attempt bound, at the call's window, or at shutdown.
    pub(crate) unanswered: AtomicU64,
    /// Forwards, already settled and still re-sending unanswered, that a newer cancel of the same term replaced
    /// (#826's review, F2): at most one forward per term runs.
    pub(crate) superseded: AtomicU64,
    /// Cancels of a term whose forward was still waiting for its receipt: they joined it and sent nothing of their own
    /// (#826's review, F2).
    pub(crate) joined: AtomicU64,
    /// As a provider: repeats of a forward that joined the answer already in progress for the same term instead of
    /// waiting on their own (#826's review, F1).
    pub(crate) provider_joined: AtomicU64,
    /// Forwards' envelopes signed again, at [`CANCEL_FORWARD_RESIGN_AFTER_MS`] (§9 O14).
    pub(crate) resigned: AtomicU64,
    /// §9 O17: `/a2a` cancels answered at the bound, `metadata.mycelium.cancel = "delivery_unknown"`, while their write
    /// ran on (`mycelium_gateway_cancel_answers_delivery_unknown_total`).
    pub(crate) door_answers_delivery_unknown: AtomicU64,
    /// §9 O17: `/a2a` cancels that joined the write of a cancel of the same task in flight and started none.
    pub(crate) door_writes_joined: AtomicU64,
    /// §9 O17: dispatch-side revokes (a call cancelled before it was sent, a call not sent) answered at the bound while
    /// their write ran on (`mycelium_gateway_call_revokes_past_bound_total{site}`).
    pub(crate) revokes_past_bound: AtomicU64,
    /// As a provider: the frames the cancel receiver verified, whose exact repeats it answers from its own answer
    /// (§9 O14).
    pub(crate) repeats: Arc<super::exact_repeats::ExactRepeats>,
    /// The forward running for each term, by term.
    in_flight: papaya::HashMap<String, Arc<InFlight>>,
}

/// One term's running forward: its receipt's class once settled, and the signal that a newer cancel replaced it.
#[derive(Default)]
struct InFlight {
    class: OnceLock<CancelClass>,
    note: tokio::sync::Notify,
    /// `notify_one`: the permit is kept for the forward's loop if it is not waiting at that moment.
    superseded: tokio::sync::Notify,
}

impl InFlight {
    fn settled(&self, class: &CancelClass) {
        let _ = self.class.set(class.clone());
        self.note.notify_waiters();
    }

    /// Its forward ended without settling (a panic): whoever joined it is answered no answer, never a negative.
    fn abandon(&self) {
        if self.class.get().is_none() {
            self.settled(&CancelClass::DeliveryUnknown);
        }
    }

    /// The running forward's receipt class, waiting up to `within_ms` for it.
    async fn receipt(&self, within_ms: u64) -> Option<CancelClass> {
        let mut deadline = mycelium_core::sim_seam::deadline_ms("authority/cancel-forward-joined", within_ms);
        loop {
            let noted = self.note.notified();
            tokio::pin!(noted);
            noted.as_mut().enable();
            if let Some(class) = self.class.get() {
                return Some(class.clone());
            }
            deadline.unless(noted).await?;
        }
    }
}

impl ForwardStats {
    fn note_attempt(&self, retry: bool) {
        self.attempts.fetch_add(1, Ordering::Relaxed);
        if retry {
            self.retries.fetch_add(1, Ordering::Relaxed);
        }
        #[cfg(feature = "metrics")]
        metrics::counter!("mycelium_gateway_call_cancel_forward_attempts_total", "attempt" => if retry { "retry" } else { "first" }).increment(1);
    }

    fn note_outcome(&self, outcome: &'static str) {
        let n = match outcome {
            "answered_first" => &self.answered_first,
            "answered_on_retry" => &self.answered_on_retry,
            "answered_after_receipt" => &self.answered_after_receipt,
            "superseded" => &self.superseded,
            _ => &self.unanswered,
        };
        n.fetch_add(1, Ordering::Relaxed);
        #[cfg(feature = "metrics")]
        metrics::counter!("mycelium_gateway_call_cancel_forwards_total", "outcome" => outcome).increment(1);
    }

    /// The `/stats` object.
    pub(crate) fn to_json(&self) -> Value {
        let n = |a: &AtomicU64| a.load(Ordering::Relaxed);
        json!({
            "attempts": n(&self.attempts),
            "retries": n(&self.retries),
            "answered_first": n(&self.answered_first),
            "answered_on_retry": n(&self.answered_on_retry),
            "answered_after_receipt": n(&self.answered_after_receipt),
            "unanswered": n(&self.unanswered),
            "superseded": n(&self.superseded),
            "joined": n(&self.joined),
            "provider_joined": n(&self.provider_joined),
            "resigned": n(&self.resigned),
            "door_answers_delivery_unknown": n(&self.door_answers_delivery_unknown),
            "door_writes_joined": n(&self.door_writes_joined),
            "revokes_past_bound": n(&self.revokes_past_bound),
            "provider_exact_repeats": n(&self.repeats.answered),
            "provider_exact_repeats_unanswered": n(&self.repeats.unanswered),
            "provider_exact_repeats_not_held": n(&self.repeats.full),
            "provider_exact_repeats_promoted": n(&self.repeats.promoted),
        })
    }
}

/// **One forward per term** (#826's review, F2): a cancel of a term whose forward is still waiting for its receipt
/// joins it — its answer is that receipt, and it sends nothing of its own; a cancel of a term whose forward has settled
/// and is still re-sending unanswered replaces it (the old one stops, `superseded`) and starts afresh, so a cancel asked
/// again is forwarded again, as before. So repeated door cancels and `cancel_call`s never run more than one forward, and
/// its at most ten live attempts, per term.
///
/// `repeat`: the term was revoked before this cancel (#956), so a `not_running` answered to this forward is read as
/// [`CancelClass::Forgotten`] ([`read_repeat`]). A cancel that joins a forward in progress is given that forward's
/// receipt, already so read.
#[allow(clippy::too_many_arguments)]
pub(super) async fn forward_once(
    ctx: &Arc<TaskCtx>,
    term: &str,
    target: NodeId,
    checkpoint: &SignedRevocationCheckpoint,
    window_end_ms: u64,
    repeat: bool,
    settle: impl FnOnce(CancelClass),
) {
    let stats = &ctx.call_issuer.cancel_forwards;
    let mine = Arc::new(InFlight::default());
    // Bounded: each pass either takes the term, joins, or replaces a settled forward; a lost race goes round again.
    for _ in 0..8 {
        let current = match stats.in_flight.pin().try_insert(term.to_string(), Arc::clone(&mine)) {
            Ok(_) => None,
            Err(occupied) => Some(Arc::clone(occupied.current)),
        };
        let Some(current) = current else { break };
        if current.class.get().is_none() {
            stats.joined.fetch_add(1, Ordering::Relaxed);
            let class = current.receipt(CANCEL_FORWARD_TIMEOUT_MS + 1_000).await.unwrap_or(CancelClass::DeliveryUnknown);
            return settle(class);
        }
        // Settled, still re-sending: replace it, if it is still the one there (retry-safe: the closure decides on its
        // arguments alone).
        let replaced = matches!(
            stats.in_flight.pin().compute(term.to_string(), |entry| match entry {
                Some((_, cur)) if Arc::ptr_eq(cur, &current) => papaya::Operation::Insert(Arc::clone(&mine)),
                _ => papaya::Operation::Abort(()),
            }),
            papaya::Compute::Updated { .. }
        );
        if replaced {
            current.superseded.notify_one();
            break;
        }
    }
    // Removed however the forward ends — a panic in it included (#826's confirm round): an entry left unsettled would
    // have every later cancel of the term join it, wait 6 s and send nothing.
    let _entry = Entry { map: &stats.in_flight, key: term.to_string(), mine: Arc::clone(&mine), on_drop: InFlight::abandon };
    let wrapped = |class: CancelClass| {
        let class = read_repeat(class, repeat);
        mine.settled(&class);
        settle(class);
    };
    forward(ctx, target, checkpoint, window_end_ms, &mine, wrapped).await;
}

/// **Send the revoking checkpoint to `target` until it answers** (§9 O13, the maintainer's decision of 2026-11-22: the
/// gateway keeps its promise that the provider hears of the cancel by its own effort). A self envelope carries each
/// attempt (`rpc_call_ctx`), which is what lets the provider know it came from the issuing gateway.
///
/// The cancel-forward is a best-effort Individual signal on the gateway's outbound queues, which drop a frame when they
/// are full; nothing tells the gateway a send was dropped. So an attempt is sent at once and again on the back-off
/// ([`retry_delay_ms`]: 500 ms, doubling to [`CANCEL_FORWARD_RETRY_CAP_MS`]) while no answer has come, each waiting
/// [`CANCEL_FORWARD_TIMEOUT_MS`] for its own answer — the attempts overlap, so a provider still waiting for the work to
/// end ([`CANCEL_CONFIRM_WAIT_MS`]) is not cut off — and the first answer of any attempt ends the forward.
///
/// **A re-send is the same signed envelope** (§9 O14): the envelope is signed once and its bytes sent again, only the
/// correlation nonce new, so a provider that verified it answers the repeat from its own answer — the first attempt's,
/// given or in progress — without verifying it again or doing anything new; one whose first copy never arrived
/// verifies it as the first. It is signed afresh at [`CANCEL_FORWARD_RESIGN_AFTER_MS`], before the provider would
/// refuse it as stale.
///
/// **And when the provider has restarted since it was signed.** An envelope names the process it is for, and the one this gateway knew of can have gone: then the
/// provider's new process refuses the copy and says who it is, and the same bytes would be refused each time. So the next attempt is signed for that one, and
/// goes out at once. That takes an answer to this attempt in the provider's name, which is not signed: a false one costs a new signature for an answer, and no
/// more attempts than a provider that is silent, for only the first goes out at once. When the process it names started is not asked: a clock that was put right makes the one that is there look the older.
///
/// **A provider that does not know this node's key yet** refuses an attempt `unknown_signer` before it reads it (#753).
/// That is no answer: the forward goes on, first after the waits a refused call is sent again after
/// (`gateway_caller::UNKNOWN_SIGNER_RESEND_MS`), and the receipt is that refusal only if every attempt met it.
///
/// `settle` is called **once**, with the receipt's class: the first answer, if one comes within
/// [`CANCEL_FORWARD_TIMEOUT_MS`] of the first attempt, else [`CancelClass::DeliveryUnknown`] — when the caller is
/// answered is as before this retry. Unanswered then, the forward goes on, on the back-off
/// ([`retry_delay_ms`]), so the provider still hears of the cancel before the KV's repair; an answer then is counted
/// (`answered_after_receipt`) and the receipt stands. No attempt is sent past [`MAX_CANCEL_FORWARD_ATTEMPTS`], once
/// `window_end_ms` has passed (the first excepted — the provider answers it from what it holds), or once the node is
/// shutting down; on shutdown the forward stops at once and its unanswered attempts are dropped.
async fn forward(ctx: &Arc<TaskCtx>, target: NodeId, checkpoint: &SignedRevocationCheckpoint, window_end_ms: u64, in_flight: &InFlight, settle: impl FnOnce(CancelClass)) {
    let Ok(payload) = serde_json::to_vec(&json!({ "v": 1, "checkpoint": checkpoint })) else { return settle(CancelClass::DeliveryUnknown) };
    let payload = Bytes::from(payload);
    #[cfg(not(test))]
    let resign_after = CANCEL_FORWARD_RESIGN_AFTER_MS;
    #[cfg(test)]
    let resign_after = test_hooks::resign_after(&ctx.node_id).unwrap_or(CANCEL_FORWARD_RESIGN_AFTER_MS);
    // §9 O14: signed once, re-sent as the same bytes; signed again only near the provider's freshness bound.
    let mut signed: Option<(u64, Bytes)> = None;
    // The process `signed` is for, as known then; and whether an attempt has gone out early for a new one.
    let (mut signed_for, mut renamed) = (None, false);
    // A test stands in for a forward never sent: the receipt says `DeliveryUnknown` at once, and only the KV carries it.
    #[cfg(test)]
    test_hooks::forward_gate(&ctx.node_id).await;
    #[cfg(test)]
    if test_hooks::forward_suppressed(&ctx.node_id) {
        return settle(CancelClass::DeliveryUnknown);
    }
    #[cfg(test)]
    if test_hooks::take_panic(&test_hooks::PANIC_IN_FORWARD, &ctx.node_id) {
        panic!("a test's planted panic in the cancel-forward");
    }
    let stats = &ctx.call_issuer.cancel_forwards;
    let mut shutdown = ctx.shutdown_tx.subscribe();
    use mycelium_core::sim_seam::{deadline_ms, first_of, Deadline, First};
    // Two bounds, each one wait of one length however often the loop comes round (#833): when the caller is answered, and when the
    // next attempt is due. `due`: an attempt is due now.
    let mut receipt = deadline_ms("authority/cancel-forward-receipt", CANCEL_FORWARD_TIMEOUT_MS);
    let mut retry: Option<Deadline> = None;
    let mut due = true;
    let mut settle = Some(settle);
    let mut attempts: tokio::task::JoinSet<(u32, Result<Bytes, super::rpc::RpcError>)> = tokio::task::JoinSet::new();
    let mut sent: u32 = 0;
    let mut answered = false;
    let mut superseded = false;
    // The attempts the provider refused because it does not know this node's key (#753), and that refusal.
    let mut refused: Vec<u32> = Vec::new();
    let mut refusal: Option<CancelClass> = None;
    // The class while no attempt has a real answer: the refusal where every attempt met it, for then the provider acted on
    // none of them.
    let unanswered = |refused: &[u32], refusal: &Option<CancelClass>, sent: u32| match refusal {
        Some(refusal) if refused.len() == sent as usize => refusal.clone(),
        _ => CancelClass::DeliveryUnknown,
    };
    loop {
        if *shutdown.borrow() {
            break;
        }
        if std::mem::take(&mut due) {
            retry = None;
            let now_ms = ctx.hlc.decision_now_ms();
            if sent < MAX_CANCEL_FORWARD_ATTEMPTS && (sent == 0 || now_ms < window_end_ms) {
                let framed = match &signed {
                    Some((at, framed)) if !needs_resign(*at, now_ms, resign_after) => framed.clone(),
                    _ => {
                        if sent > 0 {
                            stats.resigned.fetch_add(1, Ordering::Relaxed);
                        }
                        let _ = super::rpc::name_for(ctx, &target, Duration::from_millis(200)).await;
                        signed_for = ctx.names.of(&target);
                        let framed = super::rpc::frame_own(ctx, &target, CANCEL_RPC_KIND, payload.clone());
                        signed = Some((now_ms, framed.clone()));
                        framed
                    }
                };
                let (ctx2, target, i) = (Arc::clone(ctx), target.clone(), sent);
                attempts.spawn(async move { (i, attempt(&ctx2, target, framed).await) });
                sent += 1;
                stats.note_attempt(sent > 1);
                retry = (sent < MAX_CANCEL_FORWARD_ATTEMPTS).then(|| deadline_ms("authority/cancel-forward-retry", retry_delay_ms(sent)));
            }
        }
        if retry.is_none() && attempts.is_empty() {
            break;
        }
        enum Event {
            Shutdown,
            Superseded,
            Attempt(Result<(u32, Result<Bytes, super::rpc::RpcError>), tokio::task::JoinError>),
        }
        let event = async {
            tokio::select! {
                biased;
                _ = shutdown.wait_for(|v| *v) => Event::Shutdown,
                _ = in_flight.superseded.notified() => Event::Superseded,
                Some(done) = attempts.join_next(), if !attempts.is_empty() => Event::Attempt(done),
            }
        };
        // The receipt first: a loop that was held past both would send once more, and an attempt without an answer turns the refusal
        // that every attempt so far met into `delivery_unknown`.
        let receipts = settle.is_some();
        let mut bounds: Vec<&mut Deadline> = Vec::with_capacity(2);
        if receipts { bounds.push(&mut receipt); }
        bounds.extend(retry.as_mut());
        match first_of(&mut bounds, event).await {
            First::Ran(0) if receipts => {
                if let Some(settle) = settle.take() { settle(unanswered(&refused, &refusal, sent)); }
            }
            First::Ran(_) => due = true,
            First::Other(Event::Shutdown) => break,
            First::Other(Event::Superseded) => {
                superseded = true;
                break;
            }
            First::Other(Event::Attempt(Ok((_, Err(super::rpc::RpcError::CalleeRestarted))))) => {
                // An answer to an older attempt finds the newer one signed for that process already.
                if ctx.names.of(&target) != signed_for && signed.take().is_some() && !std::mem::replace(&mut renamed, true) {
                    retry = retry.take().map(|r| r.sooner(deadline_ms("authority/cancel-forward-retry", 1)));
                }
            }
            First::Other(Event::Attempt(done)) => {
                if let Ok((i, Ok(bytes))) = done {
                    // #753: the provider may learn this node's key a moment later, and must hear of the cancel then: the
                    // call it cancels can have reached it by now. Sent again as a call is, then on the back-off.
                    if let class @ CancelClass::Refused(_) = read_answer(&bytes)
                        && matches!(&class, CancelClass::Refused(why) if why == super::gateway_caller::CallerError::UnknownSigner.code())
                    {
                        let soon = super::gateway_caller::UNKNOWN_SIGNER_RESEND_MS.get(refused.len());
                        if let Some(ms) = soon {
                            retry = retry.take().map(|r| r.sooner(deadline_ms("authority/cancel-forward-retry", *ms)));
                        }
                        refused.push(i);
                        refusal = Some(class);
                        continue;
                    }
                    // #956: a re-send's answer follows an attempt that may have reached the provider and stopped the
                    // work, its answer lost; a `not_running` to it cannot be told from a stop the provider evicted.
                    // An attempt refused above reached no one who could act on it.
                    let class = read_repeat(read_answer(&bytes), (0..i).any(|earlier| !refused.contains(&earlier)));
                    match settle.take() {
                        Some(settle) => {
                            stats.note_outcome(if i == 0 { "answered_first" } else { "answered_on_retry" });
                            settle(class);
                        }
                        None => stats.note_outcome("answered_after_receipt"),
                    }
                    answered = true;
                    break;
                }
            }
        }
    }
    // Dropped with the set: no unanswered attempt outlives the forward.
    attempts.abort_all();
    if superseded {
        stats.note_outcome("superseded");
    } else if !answered {
        stats.note_outcome("unanswered");
    }
    if let Some(settle) = settle.take() {
        settle(unanswered(&refused, &refusal, sent));
    }
}

/// One attempt of a cancel-forward: the request — `framed`, the forward's signed envelope — and the provider's answer
/// within [`CANCEL_FORWARD_TIMEOUT_MS`].
async fn attempt(ctx: &TaskCtx, target: NodeId, framed: Bytes) -> Result<Bytes, super::rpc::RpcError> {
    #[cfg(test)]
    {
        test_hooks::note_attempt(&ctx.node_id, ctx.hlc.decision_now_ms(), &framed);
        // A test stands in for a send the gateway's outbound queue dropped: nothing reaches the provider, and the
        // attempt's answer never comes.
        if test_hooks::send_dropped(&ctx.node_id) {
            mycelium_core::sim_seam::sleep_ms("authority/cancel-forward-dropped", CANCEL_FORWARD_TIMEOUT_MS).await;
            return Err(super::rpc::RpcError::Timeout);
        }
    }
    // B1: the forward rides the control lane too, so it waits behind none of this node's gossip to the provider, nor
    // behind the provider's reader of that gossip (`docs/design/control-lane.md`).
    let reply = super::rpc::rpc_call_framed_control(ctx, target, Arc::from(CANCEL_RPC_KIND), framed, Duration::from_millis(CANCEL_FORWARD_TIMEOUT_MS)).await;
    // A refusal is an answer here, and read as the provider's own are (`read_answer`).
    let reply = match reply {
        Err(super::rpc::RpcError::Refused(r)) => Ok(r.body().into()),
        reply => reply,
    };
    // A test stands in for a forward delivered whose answer is lost (#821's confirm round): the provider acted on it.
    #[cfg(test)]
    if reply.is_ok() && test_hooks::answer_lost(&ctx.node_id) {
        mycelium_core::sim_seam::sleep_ms("authority/cancel-forward-dropped", CANCEL_FORWARD_TIMEOUT_MS).await;
        return Err(super::rpc::RpcError::Timeout);
    }
    reply
}

/// **How a gateway reads a `not_running` it cannot tell from a forgotten stop** (#956): the answer to a forward sent
/// after an earlier one — a cancel repeated after the term was revoked, or a re-send within one forward. The earlier
/// forward may have stopped the work, its answer lost; a provider that has since evicted that stop's record and
/// predates [`CancelClass::Forgotten`] answers `not_running`, which would read a stop as a completion. Read
/// `Forgotten`: not known. Every other class, and any class on a first forward, stands as answered.
fn read_repeat(class: CancelClass, repeat: bool) -> CancelClass {
    match class {
        CancelClass::NotRunning if repeat => CancelClass::Forgotten,
        other => other,
    }
}

/// A provider's answer as a class: its `class`, or — a refusal at its receive boundary, which names a `reason` —
/// `Refused`. Anything else was not an answer to this question.
fn read_answer(bytes: &[u8]) -> CancelClass {
    let Ok(v) = serde_json::from_slice::<Value>(bytes) else { return CancelClass::DeliveryUnknown };
    if let Some(label) = v.get("class").and_then(Value::as_str) {
        return CancelClass::from_label(label, v.get("reason").and_then(Value::as_str)).unwrap_or(CancelClass::DeliveryUnknown);
    }
    match v.get("reason").and_then(Value::as_str) {
        Some(reason) => CancelClass::Refused(reason.to_string()),
        None => CancelClass::DeliveryUnknown,
    }
}

/// The end of an `/a2a` send, held while a cancel of its call decides.
#[cfg(feature = "a2a")]
#[derive(Clone, Debug)]
pub(crate) enum Parked {
    /// The skill's answer.
    Answer(super::a2a::Task),
    /// The provider's word that the call's authority lapsed while it ran.
    Cancelled,
}

/// **A door's handle on one call it dispatches.** The dispatch fills in the term once the call's records are on disk;
/// the door's cancel sets the flag and reads the term. Either order is caught: each side writes its half and then
/// reads the other's, behind a sequentially consistent fence, so at least one sees both.
#[derive(Default, Debug)]
pub(crate) struct CallSink {
    term: OnceLock<String>,
    /// What the door calls this call by, for the gateway's journal; `None` for a caller with no identity, which nobody could ask for
    /// again.
    handle: Option<CallHandle>,
    /// The call is an earlier process's, so no send of it can answer here.
    earlier: bool,
    cancelled: AtomicBool,
    /// What the provider answered each of the door's forwards, by the order they were noted (#821's review, F1): the
    /// `/a2a` door reads it to tell the stop's own answer from a call that completed on its own. Every forward's answer
    /// is kept, not only the first (ER26's round 2): a later cancel forwards again and reads its own forward's answer,
    /// so one forward whose answer was lost does not leave every later cancel reading `DeliveryUnknown`. One entry per
    /// cancel of the call.
    forwarded: papaya::HashMap<u64, CancelClass>,
    /// How many forwards' answers have been noted: the key of the newest in `forwarded` (claimed just before it is
    /// inserted).
    forwards_noted: AtomicU64,
    forwarded_note: tokio::sync::Notify,
    /// The `/a2a` door's send answered while its cancel was being recorded: parked here, not in the task table, for
    /// the cancel to decide (#821's review, F1).
    #[cfg(feature = "a2a")]
    parked: OnceLock<Parked>,
    /// How many `/a2a` cancels of this call are deciding the task's record now (ER26): a send whose answer arrives once
    /// a cancel has begun waits until none is, then answers what the record says. Counted by [`DecidingGuard`].
    #[cfg(feature = "a2a")]
    deciding: std::sync::atomic::AtomicUsize,
    #[cfg(feature = "a2a")]
    deciding_note: tokio::sync::Notify,
    /// §9 O17: the `/a2a` cancel's write in flight for this call, if one is — the one slot, keyed by `()`, so a repeat
    /// cancel joins it ([`CallSink::door_write`]). Left by [`DoorWriteEnd`].
    #[cfg(feature = "a2a")]
    door_write: papaya::HashMap<(), Arc<DoorWrite>>,
}

impl CallSink {
    /// The handle on a call `door` is about to dispatch for `principal`, which its client calls `names`.
    pub(crate) fn of(door: &'static str, principal: Option<&str>, names: [&str; 2]) -> Self {
        Self { handle: call_handle(door, principal, names), ..Self::default() }
    }

    /// The handle on a call an earlier process of this gateway sent.
    fn of_earlier(term: String, handle: CallHandle) -> Self {
        Self { term: OnceLock::from(term), earlier: true, handle: Some(handle), ..Self::default() }
    }

    /// What this call's client calls it names no call of an earlier process any more.
    #[cfg_attr(not(feature = "a2a"), allow(dead_code))] // the `/a2a` door's, for a call that had ended
    pub(crate) fn forget_earlier(&self, ctx: &TaskCtx) {
        if let Some(handle) = &self.handle {
            ctx.call_issuer.journal.forget(handle);
        }
    }

    /// Whether an earlier process of this gateway sent the call.
    #[cfg_attr(not(feature = "a2a"), allow(dead_code))] // read by the `/a2a` door's `decide_cancel`
    pub(crate) fn is_earlier(&self) -> bool {
        self.earlier
    }

    /// The term the dispatch minted, once it has.
    pub(crate) fn term(&self) -> Option<&str> {
        self.term.get().map(String::as_str)
    }

    /// Has a door's cancel begun for this call? (Its forward may already have stopped the call.)
    #[cfg_attr(not(feature = "a2a"), allow(dead_code))] // read by the `/a2a` door's `TaskReservation::complete`
    pub(crate) fn cancel_asked(&self) -> bool {
        self.cancelled.load(Ordering::SeqCst)
    }

    /// Park the end of the send of `task_id` while the cancel decides; `false` if one is parked already.
    #[cfg(feature = "a2a")]
    pub(crate) fn park(&self, _task_id: &str, end: Parked) -> bool {
        #[cfg(test)]
        test_hooks::PARKED_TASKS.pin().insert(_task_id.to_string());
        self.parked.set(end).is_ok()
    }

    /// The send's answer, if one was parked while the cancel ran.
    #[cfg(feature = "a2a")]
    pub(crate) fn parked(&self) -> Option<&Parked> {
        self.parked.get()
    }

    /// A cancel of this call begins deciding the task's record; it has decided when the guard drops — on every exit,
    /// and when its request ends first. Taken before the cancel sets the flag, so a send that sees the flag sees it.
    #[cfg(feature = "a2a")]
    pub(crate) fn begin_deciding(self: &Arc<Self>) -> DecidingGuard {
        self.deciding.fetch_add(1, Ordering::SeqCst);
        DecidingGuard(Arc::clone(self))
    }

    /// **The `/a2a` cancel's write for this call** (§9 O17): the one in flight, joined — `false` — or a fresh one this
    /// cancel is to start — `true`. Retry-safe: the insert takes a value built before it, and only the cancel whose
    /// value went in starts the write.
    #[cfg(feature = "a2a")]
    pub(crate) fn door_write(&self) -> (Arc<DoorWrite>, bool) {
        let fresh = Arc::new(DoorWrite::default());
        let map = self.door_write.pin();
        let write = Arc::clone(map.get_or_insert((), Arc::clone(&fresh)));
        let begins = Arc::ptr_eq(&write, &fresh);
        (write, begins)
    }

    /// **Wait until no cancel of this call is deciding the task's record** (ER26). Not bounded here: it is the cancels'
    /// own wait — each one's durable write, which has no timeout of its own, and the forward's answer within
    /// [`CANCEL_FORWARD_TIMEOUT_MS`] and a second. Since §9 O17 the deciding is a cancel's background task
    /// ([`DoorWrite`]), so this waits on the write, not on any caller's answer.
    #[cfg(feature = "a2a")]
    pub(crate) async fn decided(&self) {
        loop {
            let noted = self.deciding_note.notified();
            tokio::pin!(noted);
            noted.as_mut().enable();
            if self.deciding.load(Ordering::SeqCst) == 0 {
                return;
            }
            noted.await;
        }
    }

    /// How many forwards' answers have been noted so far: a cancel reads this before it forwards, and asks
    /// [`forwarded_class`](Self::forwarded_class) for an answer noted after it.
    #[cfg_attr(not(feature = "a2a"), allow(dead_code))] // read by the `/a2a` door
    pub(crate) fn forwards_noted(&self) -> u64 {
        self.forwards_noted.load(Ordering::SeqCst)
    }

    /// **What the provider answered a forward noted after `after`**, waiting up to `within_ms` for one (the forward
    /// times itself out at [`CANCEL_FORWARD_TIMEOUT_MS`]): a **decisive** answer (`stopped`, `not_running`) among them if
    /// any — a concurrent cancel's `DeliveryUnknown` never masks one (ER26's round 3) — else the newest. `None`: no
    /// answer was noted in time — read as no stop seen.
    #[cfg_attr(not(feature = "a2a"), allow(dead_code))] // read by the `/a2a` door
    pub(crate) async fn forwarded_class(&self, after: u64, within_ms: u64) -> Option<CancelClass> {
        let mut deadline = mycelium_core::sim_seam::deadline_ms("authority/cancel-forwarded", within_ms);
        loop {
            let noted = self.forwarded_note.notified();
            tokio::pin!(noted);
            noted.as_mut().enable();
            if let Some(class) = self.answer_after(after) {
                return Some(class);
            }
            deadline.unless(noted).await?;
        }
    }

    /// The answer `forwarded_class` reads now: the newest decisive one noted after `after`, else the newest noted.
    #[cfg_attr(not(feature = "a2a"), allow(dead_code))] // read by the `/a2a` door
    fn answer_after(&self, after: u64) -> Option<CancelClass> {
        let map = self.forwarded.pin();
        let mut answers: Vec<(u64, CancelClass)> = map.iter().filter(|(k, _)| **k > after).map(|(k, v)| (*k, v.clone())).collect();
        answers.sort_by_key(|(k, _)| *k);
        answers.iter().rev().find(|(_, c)| is_decisive(c)).or(answers.last()).map(|(_, c)| c.clone())
    }

    /// A decisive answer the provider has already given for this call, if any (ER26's round 3).
    #[cfg_attr(not(feature = "a2a"), allow(dead_code))] // read by the `/a2a` door
    pub(crate) fn decisive(&self) -> Option<CancelClass> {
        self.forwarded.pin().values().find(|c| is_decisive(c)).cloned()
    }

    fn note_forwarded(&self, class: &CancelClass) {
        // The key is claimed first; a reader that sees the count before the entry is in waits for the notify below.
        let next = self.forwards_noted.fetch_add(1, Ordering::SeqCst) + 1;
        let map = self.forwarded.pin();
        map.insert(next, class.clone());
        // Bounded (ER26's round 3): past `MAX_FORWARD_ANSWERS`, the oldest non-decisive answers go, logged; a decisive
        // one is kept (it also stops further forwards, `cancel_at_door`).
        if map.len() > MAX_FORWARD_ANSWERS {
            let mut stale: Vec<u64> = map.iter().filter(|(k, c)| **k != next && !is_decisive(c)).map(|(k, _)| *k).collect();
            stale.sort_unstable();
            for key in stale.into_iter().take(map.len() - MAX_FORWARD_ANSWERS) {
                if let Some(dropped) = map.remove(&key) {
                    tracing::warn!(term = ?self.term(), key, class = dropped.label(), "a call's oldest undecisive cancel-forward answer was dropped at the bound");
                }
            }
        }
        drop(map);
        self.forwarded_note.notify_waiters();
    }
}

/// How many forwards' answers a [`CallSink`] keeps (ER26's round 3).
const MAX_FORWARD_ANSWERS: usize = 16;

/// `stopped` and `not_running`: the provider said how the work ended.
fn is_decisive(class: &CancelClass) -> bool {
    matches!(class, CancelClass::Stopped | CancelClass::NotRunning)
}

/// One `/a2a` cancel deciding a task's record ([`CallSink::begin_deciding`]); dropped, it has decided.
#[cfg(feature = "a2a")]
pub(crate) struct DecidingGuard(Arc<CallSink>);

#[cfg(feature = "a2a")]
impl Drop for DecidingGuard {
    fn drop(&mut self) {
        self.0.deciding.fetch_sub(1, Ordering::SeqCst);
        self.0.deciding_note.notify_waiters();
    }
}

tokio::task_local! {
    /// The handle of the call the current door is dispatching, if the door holds one (`/mcp`, `/a2a`): set around the
    /// dispatch with `CALL_SINK.scope(..)`, read by `gateway_rpc_call_with_mandate` once the mint is on disk.
    pub(crate) static CALL_SINK: Arc<CallSink>;
}

/// The dispatch's half: the call of `term` is minted and its records are on disk. Fills the current door's sink, and
/// answers whether the door has cancelled the call already — then the term is revoked here, and the call must not be
/// sent. `false` with no sink in scope.
pub(crate) async fn cancelled_before_sent(ctx: &TaskCtx, term: &str) -> bool {
    let Ok(sink) = CALL_SINK.try_with(Arc::clone) else { return false };
    let _ = sink.term.set(term.to_string());
    std::sync::atomic::fence(Ordering::SeqCst);
    if !sink.cancelled.load(Ordering::SeqCst) {
        return false;
    }
    // Nothing was sent, so there is nothing to forward: the revocation on disk is the whole cancel. The answer — not
    // sent — is true whether or not it is on disk yet, so it waits no longer than the bound (§9 O17).
    revoke_within_bound(ctx, term, "cancelled_before_sent").await;
    true
}

/// **Is the call being dispatched not to be sent, or sent again?** (#753: a call refused `unknown_signer` is sent again.) Its
/// door has cancelled it, or its term is revoked, by a door or by `cancel_call`. Both are set before the cancel is
/// forwarded.
pub(crate) fn not_to_be_sent(ctx: &TaskCtx, term: Option<&str>) -> bool {
    CALL_SINK.try_with(|sink| sink.cancel_asked()).unwrap_or(false)
        || term.is_some_and(|term| ctx.call_issuer.is_revoked(term))
}

/// **A dispatch-side revoke, answered within the bound** (§9 O17): the call of `term` was not sent — cancelled before
/// it was sent, or never handed on (#864) — so its term is revoked on disk, with nothing to forward. The revoke runs on
/// a task of its own and this waits for it no longer than [`cancel_answer_bound_ms`] from its start: the dispatch's
/// answer is about the send, true whether or not the revocation is on disk yet, and the mandate never left this node.
/// Past the bound the write runs on, never dropped — synced, applied and gossiped as an unbounded one is — and is
/// counted (`revokes_past_bound`). A write the disk refuses is logged, as before. Without the node's context to run it
/// on (`CallIssuer::owner`, set at start) it runs here, unbounded, as before §9 O17.
pub(crate) async fn revoke_within_bound(ctx: &TaskCtx, term: &str, site: &'static str) {
    let mut bound = mycelium_core::sim_seam::deadline_ms("authority/revoke-bound", cancel_answer_bound_ms(ctx));
    let report = move |term: &str, r: Result<bool, super::call_issuer::RevokeRefusal>| {
        if let Err(e) = r {
            tracing::warn!(term, site, "a call not sent could not be revoked as it should be: {e:?}");
        }
    };
    let Some(owner) = ctx.call_issuer.owner.get().and_then(std::sync::Weak::upgrade) else {
        report(term, super::call_issuer::revoke(ctx, term).await);
        return;
    };
    let (done_tx, done_rx) = tokio::sync::oneshot::channel::<()>();
    let (ctx2, term2) = (Arc::clone(&owner), term.to_string());
    #[cfg(test)]
    let done_tx = (!test_hooks::DROP_REVOKE_SENDER.pin().contains_key(&ctx.node_id.to_string())).then_some(done_tx);
    #[cfg(not(test))]
    let done_tx = Some(done_tx);
    owner.spawn_task(async move {
        report(&term2, super::call_issuer::revoke(&ctx2, &term2).await);
        if let Some(tx) = done_tx {
            let _ = tx.send(());
        }
    });
    // Written only on the task's own word: a sender dropped without it (the task dropped — spawned at shutdown, or
    // aborted) is not a write done, and is answered and counted as one past the bound (#1028's review, M5).
    let written = matches!(bound.unless(done_rx).await, Some(Ok(())));
    if !written {
        ctx.call_issuer.cancel_forwards.revokes_past_bound.fetch_add(1, Ordering::Relaxed);
        #[cfg(feature = "metrics")]
        metrics::counter!("mycelium_gateway_call_revokes_past_bound_total", "site" => site).increment(1);
        tracing::debug!(term, site, "a call not sent is answered before its revocation is known on disk; its write runs on, if its task does");
    }
}

/// What a door's cancel did.
#[derive(Debug)]
pub(crate) enum DoorCancel {
    /// The term was revoked on disk; the forward, sent before the write, runs on, its receipt counted
    /// (`call_cancel_receipts`).
    #[cfg_attr(not(feature = "a2a"), allow(dead_code))] // [`cancel_at_door`]'s, the `/a2a` door's
    Revoked,
    /// The call is not minted yet: the dispatch, which checks the flag once the mint is on disk, revokes it and sends
    /// nothing. Or this gateway does not mint for the call, and there is nothing to revoke.
    BeforeMint,
    /// §9 O17, `/mcp`: the term was revoked here and the forward sent; the durable write runs on a task of its own, its
    /// refusal logged.
    Recording,
}

/// **The door's half of a cancel**: set the flag, and if the call is minted revoke its term — sign the revocation,
/// **forward it on a task of its own at once** (§9 O10), and record it on disk, awaited, so the door answers only once
/// that is recorded. A door answers what is known when it answers (Q2): that the gateway revoked and recorded the
/// cancel, never the provider's stop. `Err(NotDurable)`: the disk refused, and the forward was sent all the same.
#[cfg_attr(not(feature = "a2a"), allow(dead_code))] // the `/a2a` door's background write, and the tests'
pub(crate) async fn cancel_at_door(ctx: &Arc<TaskCtx>, sink: &Arc<CallSink>) -> Result<DoorCancel, CancelRefusal> {
    let Some(pending) = begin_door_cancel(ctx, sink)? else { return Ok(DoorCancel::BeforeMint) };
    super::call_issuer::finish_revoke(ctx, &pending).await?;
    Ok(DoorCancel::Revoked)
}

/// **[`cancel_at_door`]'s first step, with no await in it**: set the flag, and if the call is minted revoke its term
/// and forward the revocation on a task of its own. `Ok(None)`: not minted yet ([`DoorCancel::BeforeMint`]).
/// `Ok(Some(pending))`: what [`call_issuer::finish_revoke`](super::call_issuer::finish_revoke) is to write.
pub(crate) fn begin_door_cancel(ctx: &Arc<TaskCtx>, sink: &Arc<CallSink>) -> Result<Option<super::call_issuer::PendingRevoke>, CancelRefusal> {
    sink.cancelled.store(true, Ordering::SeqCst);
    std::sync::atomic::fence(Ordering::SeqCst);
    let Some(term) = sink.term().map(str::to_string) else { return Ok(None) };
    let pending = super::call_issuer::begin_revoke(ctx, &term)?;
    // ER26's round 3: the provider has already answered decisively for this call (`stopped` or `not_running`): it holds
    // the revocation and has said how the work ended, so no forward is sent again; the revocation is still recorded.
    if sink.decisive().is_some() {
        return Ok(Some(pending));
    }
    let (ctx2, checkpoint, target, sink2, window_end_ms, term2, repeat) =
        (Arc::clone(ctx), pending.checkpoint.clone(), pending.target.clone(), Arc::clone(sink), pending.window_end_ms, term.clone(), pending.repeat);
    ctx.spawn_task(async move {
        let settle = |class: CancelClass| {
            tracing::debug!(term = %term, class = class.label(), "a door's cancel was forwarded");
            note_receipt(&ctx2, &class);
            sink2.note_forwarded(&class);
        };
        match target {
            Some(target) => forward_once(&ctx2, &term2, target, &checkpoint, window_end_ms, repeat, settle).await,
            None => settle(CancelClass::NotForwarded),
        }
    });
    Ok(Some(pending))
}

/// What `door` calls a call of `principal`'s by. `None` for `anonymous`: whoever asked after a restart would be let cancel it.
fn call_handle(door: &'static str, principal: Option<&str>, names: [&str; 2]) -> Option<CallHandle> {
    let principal = principal.filter(|p| *p != super::gateway_caller::PRINCIPAL_ANONYMOUS)?;
    Some(CallHandle { door, principal: principal.to_string(), names: names.map(str::to_string) })
}

/// What the door calls the call being dispatched by, if a door scoped it.
pub(crate) fn door_handle() -> Option<CallHandle> {
    CALL_SINK.try_with(|sink| sink.handle.clone()).ok().flatten()
}

/// **A call of an earlier process that `principal` names so at `door`**, as the door's own handle: its cancel is
/// [`begin_door_cancel`]'s like any other.
pub(crate) fn earlier_call(ctx: &TaskCtx, door: &'static str, principal: Option<&str>, names: [&str; 2]) -> Option<Arc<CallSink>> {
    let handle = call_handle(door, principal, names)?;
    let term = ctx.call_issuer.journal.earlier(&handle)?;
    Some(Arc::new(CallSink::of_earlier(term, handle)))
}

/// The doors, as a [`CallHandle`] names them.
#[cfg_attr(not(feature = "a2a"), allow(dead_code))]
pub(crate) const DOOR_A2A: &str = "a2a";
pub(crate) const DOOR_MCP: &str = "mcp";

// ── the `/mcp` door's table ─────────────────────────────────────────────────────────────────────────────────────

/// The `/mcp` door's key for one call: the caller's principal, the `Mcp-Session-Id` it sent (empty without one) and
/// its JSON-RPC request id as JSON text — so another principal's `notifications/cancelled` for the same id finds
/// nothing.
pub(crate) type McpCallKey = (String, String, String);

/// One entry: the call's handle and when it was registered, by the monotonic clock.
pub(crate) struct McpCall {
    sink: Arc<CallSink>,
    at_ms: u64,
}

/// The table and its counters, on `CallIssuer`.
#[derive(Default)]
pub(crate) struct McpCancels {
    calls: papaya::HashMap<McpCallKey, McpCall>,
    /// A `notifications/cancelled` that found no call of its key — another principal's, a finished call, an id never
    /// sent: nothing is cancelled.
    pub(crate) unmatched: AtomicU64,
    /// A call not registered because the table held [`MAX_MCP_CANCEL_ENTRIES`] after evicting the stale: it runs, and
    /// stops only at its window.
    pub(crate) full: AtomicU64,
    /// A call not registered because a call of the same key was in flight: it runs, and stops only at its window.
    pub(crate) collisions: AtomicU64,
    /// Cancels this door revoked.
    pub(crate) cancelled: AtomicU64,
    /// Entries in `calls`, reserved before each insert: the cap's atomic half.
    count: std::sync::atomic::AtomicUsize,
    /// When the last eviction scan ran, by the monotonic clock: at most one a second.
    last_evict_ms: AtomicU64,
}

/// Removes its entry from the table when the call's dispatch ends — or its request is dropped.
pub(crate) struct McpRegistration {
    ctx: Arc<TaskCtx>,
    key: McpCallKey,
    sink: Arc<CallSink>,
}

impl McpRegistration {
    /// The call's handle, to scope its dispatch with.
    pub(crate) fn sink(&self) -> Arc<CallSink> {
        Arc::clone(&self.sink)
    }
}

impl Drop for McpRegistration {
    fn drop(&mut self) {
        let sink = Arc::clone(&self.sink);
        // Only this registration's entry: a key re-registered after a collision is not ours.
        let t = &self.ctx.call_issuer.mcp_cancels;
        if matches!(t.calls.pin().remove_if(&self.key, |_, v| Arc::ptr_eq(&v.sink, &sink)), Ok(Some(_))) {
            t.count.fetch_sub(1, Ordering::AcqRel);
        }
    }
}

/// **Register a `/mcp` call for cancellation** before its preflight, so a cancel during the preflight is caught.
/// `None` — counted — when the key is in flight already or the table is full after evicting entries older than
/// `call_mandate_ttl_secs`: that call runs and stops only at its window.
pub(crate) fn register_mcp_call(ctx: &Arc<TaskCtx>, key: McpCallKey) -> Option<McpRegistration> {
    let t = &ctx.call_issuer.mcp_cancels;
    // The monotonic clock: these are intervals of this process, and a wall clock that goes back would hold up the eviction until time caught up.
    let now = mycelium_core::sim_seam::mono_now_ns() / 1_000_000;
    #[cfg(test)]
    let now = test_hooks::mcp_table_now(&ctx.node_id).unwrap_or(now);
    // The cap is a reservation (#799's review, L5): a place is taken before the insert, so concurrent registrations
    // cannot pass it, and given back if nothing is inserted.
    if !reserve(&t.count) {
        // Full: evict what is past the window — at most one scan a second, so a full table under load does not scan
        // its 65 536 entries per registration — and try once more.
        let last = t.last_evict_ms.load(Ordering::Relaxed);
        if now.saturating_sub(last) >= 1_000 && t.last_evict_ms.compare_exchange(last, now, Ordering::AcqRel, Ordering::Relaxed).is_ok() {
            let ttl_ms = ctx.config.call_mandate_ttl_secs.saturating_mul(1_000);
            // Each with its handle: a key re-registered between the scan and the removal holds a fresh call, which
            // must keep its cancel handle (#799's confirm round, L5) — so only the entry the scan saw is removed.
            let stale: Vec<(McpCallKey, Arc<CallSink>)> = t
                .calls
                .pin()
                .iter()
                .filter(|(_, v)| now.saturating_sub(v.at_ms) > ttl_ms)
                .map(|(k, v)| (k.clone(), Arc::clone(&v.sink)))
                .collect();
            #[cfg(test)]
            test_hooks::after_evict_scan(&ctx.node_id);
            for (k, seen) in stale {
                if matches!(t.calls.pin().remove_if(&k, |_, v| Arc::ptr_eq(&v.sink, &seen)), Ok(Some(_))) {
                    t.count.fetch_sub(1, Ordering::AcqRel);
                }
            }
        }
        if !reserve(&t.count) {
            t.full.fetch_add(1, Ordering::Relaxed);
            #[cfg(feature = "metrics")]
            metrics::counter!("mycelium_gateway_mcp_cancel_table_full_total").increment(1);
            return None;
        }
    }
    let sink = Arc::new(CallSink::of(DOOR_MCP, Some(&key.0), [&key.1, &key.2]));
    match t.calls.pin().try_insert(key.clone(), McpCall { sink: Arc::clone(&sink), at_ms: now }) {
        Ok(_) => Some(McpRegistration { ctx: Arc::clone(ctx), key, sink }),
        Err(_) => {
            t.count.fetch_sub(1, Ordering::AcqRel);
            t.collisions.fetch_add(1, Ordering::Relaxed);
            None
        }
    }
}

/// Take one place in the table, if one is free.
fn reserve(count: &std::sync::atomic::AtomicUsize) -> bool {
    count.fetch_update(Ordering::AcqRel, Ordering::Acquire, |n| (n < MAX_MCP_CANCEL_ENTRIES).then_some(n + 1)).is_ok()
}

/// **`notifications/cancelled` at `/mcp`**: the caller's own call of that key is cancelled — its term revoked and
/// forwarded at once, and its durable write started on a task of its own (§9 O17: the door's `202` names only
/// "accepted", so it does not wait for the disk; the write is never dropped, and a refusal is logged). A key that
/// names no call in flight (another principal's, a finished one) is counted and cancels nothing. `Ok(None)`: unmatched. After a
/// restart the key finds a call of the earlier process too, until the client gives another call that id.
pub(crate) fn cancel_mcp_call(ctx: &Arc<TaskCtx>, key: &McpCallKey) -> Result<Option<DoorCancel>, CancelRefusal> {
    let t = &ctx.call_issuer.mcp_cancels;
    let held = t.calls.pin().get(key).map(|c| Arc::clone(&c.sink));
    let Some(sink) = held.or_else(|| earlier_call(ctx, DOOR_MCP, Some(&key.0), [&key.1, &key.2])) else {
        t.unmatched.fetch_add(1, Ordering::Relaxed);
        #[cfg(feature = "metrics")]
        metrics::counter!("mycelium_gateway_mcp_cancels_unmatched_total").increment(1);
        return Ok(None);
    };
    let Some(pending) = begin_door_cancel(ctx, &sink)? else {
        t.cancelled.fetch_add(1, Ordering::Relaxed);
        return Ok(Some(DoorCancel::BeforeMint));
    };
    t.cancelled.fetch_add(1, Ordering::Relaxed);
    let ctx2 = Arc::clone(ctx);
    ctx.spawn_task(async move {
        if let Err(e) = super::call_issuer::finish_revoke(&ctx2, &pending).await {
            tracing::warn!("mcp notifications/cancelled: the cancel was not recorded as it should be: {e:?}");
        }
    });
    Ok(Some(DoorCancel::Recording))
}

// ── the provider's half ─────────────────────────────────────────────────────────────────────────────────────────

/// A provider's refusal of a cancel-forward, as its answer.
fn refused(ctx: &TaskCtx, reason: &'static str, detail: &str) -> Vec<u8> {
    ctx.call_issuer.cancel_forwards_refused.pin().update_or_insert(reason, |n| n + 1, 1);
    #[cfg(feature = "metrics")]
    metrics::counter!("mycelium_provider_call_cancel_forwards_refused_total", "reason" => reason).increment(1);
    json!({ "v": 1, "class": "refused", "reason": reason, "detail": detail }).to_string().into_bytes()
}

/// **Who sent this cancel-forward, if it is the term's issuing gateway** — the request in an envelope its sender
/// signed as itself (`principal` = `node:{via}`, `via` its verified sender), and the checkpoint that gateway's. `Err`:
/// the refusal to answer with.
/// What `admit` hands on: the issuer, its checkpoint, and whether the reply may ride the control lane — the request
/// passed its receive boundary signed as its own sender (`via` is the frame's `sender`). The `via` check is a second
/// guard: `verify` already refuses a `via` that is not the frame's sender (`ViaMismatch`), so today it is always true
/// here; it stays so that a change to `verify` cannot let a reply ride the lane to an unproven sender.
type Admitted = (PrincipalId, SignedRevocationCheckpoint, bool);

fn admit(ctx: &TaskCtx, req: &super::rpc::RpcRequest) -> Result<Admitted, Vec<u8>> {
    let Ok(v) = serde_json::from_slice::<Value>(&req.payload()) else {
        return Err(refused(ctx, "malformed", "the cancel-forward is not JSON"));
    };
    let Some(carried) = v.get("checkpoint") else { return Err(refused(ctx, "malformed", "the cancel-forward carries no revocation checkpoint")) };
    let Ok(signed) = serde_json::from_value::<SignedRevocationCheckpoint>(carried.clone()) else {
        return Err(refused(ctx, "malformed", "the cancel-forward's revocation checkpoint is not in the 3.0 form (docs/guide/deprecations.md §280)"));
    };
    let (sender, via_is_sender) = match super::gateway_caller::verify(ctx, req) {
        Ok(Some(c)) if matches!(c.attestation, super::gateway_caller::CallerAttestation::Signed { .. }) && c.principal == node_principal(&c.via) => {
            (node_principal(&c.via), &c.via == req.sender())
        }
        _ => return Err(refused(ctx, "cancel_not_from_issuer", "a cancel-forward is accepted only in an envelope its sender signed as itself")),
    };
    if signed.checkpoint.authority.as_str() != sender {
        return Err(refused(ctx, "cancel_not_from_issuer", "the cancel-forward's sender is not the gateway that issued the term"));
    }
    let Some(by) = PrincipalId::new(&sender) else { return Err(refused(ctx, "cancel_not_from_issuer", "the sender names no principal")) };
    if ctx.execution_authority.get().is_none() {
        return Err(refused(ctx, "no_authority", "this node has no execution authority, so it holds no call to cancel"));
    }
    Ok((by, signed, via_is_sender))
}

/// A test's provider that answers as one predating `forgotten` (#956); never, outside tests.
#[cfg(test)]
fn predating(ctx: &TaskCtx) -> bool {
    test_hooks::answers_as_predating(&ctx.node_id)
}

#[cfg(not(test))]
fn predating(_ctx: &TaskCtx) -> bool {
    false
}

/// Hold the revocation, ask the work to stop, and say what happened — waiting up to [`CANCEL_CONFIRM_WAIT_MS`] for
/// work whose agent promised to stop to end, if `wait`.
pub(super) async fn answer(ctx: &TaskCtx, by: &PrincipalId, signed: &SignedRevocationCheckpoint, wait: bool) -> Vec<u8> {
    #[cfg(test)]
    if test_hooks::take_panic(&test_hooks::PANIC_IN_ANSWER, &ctx.node_id) {
        panic!("a test's planted panic in the provider's answer");
    }
    let Some(authority) = ctx.execution_authority.get() else { return refused(ctx, "no_authority", "no execution authority") };
    // A provider that does not enforce registers no work and checks no admission (#799's review, M1): it cannot see
    // whether the call runs here, and a hold would refuse nothing. It says so, and holds nothing.
    if !ctx.provider_enforcement.load(Ordering::Acquire) {
        return json!({ "v": 1, "class": "not_registered" }).to_string().into_bytes();
    }
    let now = ctx.hlc.moment();
    let class = match authority.hold_call_revocation(by, signed, now, super::fleet_of(ctx), &super::gateway_member_keys(ctx)) {
        CallRevocationHeld::Malformed => return refused(ctx, "malformed", "not a revoking checkpoint for one call: scope"),
        CallRevocationHeld::NotVerified => return refused(ctx, "not_verified", "the checkpoint does not verify under the issuing gateway's node key"),
        CallRevocationHeld::NotHeld => "not_held",
        CallRevocationHeld::Held { registered } => {
            authority.sweep(now);
            let scope = &signed.checkpoint.scope;
            match authority.call_registrations(by, scope) {
                // Nothing registered runs under the term now. If it ran here and was stopped — by this sweep or, a
                // moment earlier, by the revocation the KV carried — its stop record says how. Otherwise it ran here
                // registered and ended (`not_running`) — unless a record may have aged out since it registered
                // (`forgotten`, #956) — or this node never registered it (`not_registered`): it has not
                // arrived, or it runs here unregistered — a plain rule's call whose `call:` slot did not establish —
                // and this node cannot say which (#799's review, M1).
                (0, 0) => match signed.checkpoint.scope.strip_prefix(crate::mandate::grant::CALL_SCOPE_PREFIX).and_then(|t| authority.call_stop_recorded(by, scope, t)) {
                    Some(true) => "stopped",
                    Some(false) => "unbounded",
                    // #956: no record, and one pushed since the call's registration has aged out: a stop of it may
                    // have been among them, so "it finished on its own" is not this provider's to say.
                    None if registered && !predating(ctx) && authority.call_stop_may_be_forgotten(by, scope) => "forgotten",
                    None if registered => "not_running",
                    None => "not_registered",
                },
                (_, u) if u > 0 => "unbounded",
                _ if !wait => "stop_requested",
                _ => {
                    let mut deadline = mycelium_core::sim_seam::deadline_ms("authority/cancel-confirm", CANCEL_CONFIRM_WAIT_MS);
                    loop {
                        let ended = authority.work_ended();
                        // A registration whose agent promised to stop can still end as a release the provider cannot
                        // confirm — an SDK subscriber that answered rather than confirmed its stop (PR 3b's
                        // `served_call`) — so the end is read from its stop record, not from the count alone.
                        match authority.call_registrations(by, scope) {
                            (_, u) if u > 0 => break "unbounded",
                            (0, _) => {
                                let term = scope.strip_prefix(crate::mandate::grant::CALL_SCOPE_PREFIX).unwrap_or_default();
                                break if authority.call_stop_recorded(by, scope, term) == Some(false) { "unbounded" } else { "stopped" };
                            }
                            _ => {}
                        }
                        if deadline.unless(ended).await.is_none() {
                            break "stop_requested";
                        }
                    }
                }
            }
        }
    };
    json!({ "v": 1, "class": class }).to_string().into_bytes()
}

/// **Serve the cancel-forward** on every node, for the life of the agent: a gateway cancelling a call it sent here.
/// The receive boundary (`rpc_rx`) verifies the caller envelope first; each verified request is answered on a task of
/// its own, so one cancel's wait does not hold the next. **An exact repeat of a frame it verified** — a gateway's
/// re-send, signed once (§9 O14) — is answered before that boundary from the answer already given to it, or joins the
/// one in progress, and never reaches this loop ([`exact_repeats`](super::exact_repeats)).
pub(crate) fn serve(agent: &crate::GossipAgent) {
    let ctx = Arc::clone(&agent.service().ctx);
    let mut rx = agent.service().rpc_rx(CANCEL_RPC_KIND).answers_exact_repeats(Arc::clone(&ctx.call_issuer.cancel_forwards.repeats));
    let waits = Arc::new(tokio::sync::Semaphore::new(MAX_CONFIRM_WAITS));
    // §9 O13 (#826's review, F1): one answer in progress per `(issuer, scope)`. A gateway re-sends a forward it has not
    // heard back from, so a repeat can arrive while the first is still waiting for the work to end; it joins that wait
    // and takes no permit of its own. Otherwise a re-send finding no permit was answered `stop_requested` at once, and
    // that answer settled the gateway's receipt ahead of the first attempt's waited `stopped`.
    let answering: Arc<papaya::HashMap<(String, String), Arc<Answering>>> = Arc::new(papaya::HashMap::new());
    // Detached, as `replica_sync::serve` is: the loop ends when `rpc_rx` yields `None` at shutdown.
    tokio::spawn(async move {
        while let Some(req) = rx.recv().await {
            // A test holds the loop, so the receiver's channel fills as a slow provider's does.
            #[cfg(test)]
            test_hooks::serve_gate(&ctx.node_id).await;
            #[cfg(test)]
            test_hooks::note_served(&ctx.node_id, req.admission().is_some());
            match admit(&ctx, &req) {
                // `admit`'s refusal goes by the shared path only (#832's round-3 review): its request's `sender` is unproven.
                Err(reply) => super::rpc::rpc_respond_ctx(&ctx, &req, reply),
                Ok((by, signed, lane)) => {
                    // §9 O14, #869's review M1: only a request this check accepted puts its frame in the exact-repeat
                    // set, so signed junk `admit` refuses occupies nothing.
                    if let Some(lead) = req.repeat_lead() {
                        ctx.call_issuer.cancel_forwards.repeats.remember(&ctx, lead);
                    }
                    // B1: the answer rides the control lane back only for a request signed as its own sender.
                    let respond = move |ctx: &TaskCtx, req: &super::rpc::RpcRequest, reply: Vec<u8>| {
                        if lane { super::rpc::rpc_respond_control(ctx, req, reply) } else { super::rpc::rpc_respond_ctx(ctx, req, reply) }
                    };
                    let ctx = Arc::clone(&ctx);
                    let key = (by.as_str().to_string(), signed.checkpoint.scope.clone());
                    let mine = Arc::new(Answering::default());
                    let joined = match answering.pin().try_insert(key.clone(), Arc::clone(&mine)) {
                        Ok(_) => None,
                        Err(occupied) => Some(Arc::clone(occupied.current)),
                    };
                    match joined {
                        Some(lead) => {
                            ctx.call_issuer.cancel_forwards.provider_joined.fetch_add(1, Ordering::Relaxed);
                            tokio::spawn(async move {
                                // Bounded: the answer it joined waits at most `CANCEL_CONFIRM_WAIT_MS`. Past that (its
                                // task gone), this request is answered on its own, without a wait.
                                let reply = match lead.wait(CANCEL_CONFIRM_WAIT_MS + 1_000).await {
                                    Some(reply) => reply,
                                    None => answer(&ctx, &by, &signed, false).await,
                                };
                                respond(&ctx, &req, reply);
                            });
                        }
                        None => {
                            let permit = Arc::clone(&waits).try_acquire_owned().ok();
                            #[cfg(test)]
                            let permit = permit.filter(|_| !test_hooks::over_confirm_cap(&ctx.node_id, MAX_CONFIRM_WAITS - waits.available_permits()));
                            let answering = Arc::clone(&answering);
                            tokio::spawn(async move {
                                // Removed however this task ends — a panic in `answer` included (#826's confirm round):
                                // an entry left behind would hold every later repeat of the term to its 2 s wait.
                                let _entry = Entry { map: &answering, key: key.clone(), mine: Arc::clone(&mine), on_drop: Answering::abandon };
                                let reply = answer(&ctx, &by, &signed, permit.is_some()).await;
                                drop(permit);
                                mine.done(&reply);
                                respond(&ctx, &req, reply);
                            });
                        }
                    }
                }
            }
        }
    });
}

/// **An in-progress entry's guard** (#826's confirm round): removes `mine` from `map` when dropped — at the end of its
/// task, or as a panic unwinds it — and only if it is still `mine` there; `on_drop` first tells anyone who joined it.
struct Entry<'a, K: std::hash::Hash + Eq, V> {
    map: &'a papaya::HashMap<K, Arc<V>>,
    key: K,
    mine: Arc<V>,
    on_drop: fn(&V),
}

impl<K: std::hash::Hash + Eq, V> Drop for Entry<'_, K, V> {
    fn drop(&mut self) {
        (self.on_drop)(&self.mine);
        let _ = self.map.pin().remove_if(&self.key, |_, v| Arc::ptr_eq(v, &self.mine));
    }
}

/// One provider answer in progress, which repeats of the same forward join (§9 O13).
#[derive(Default)]
struct Answering {
    reply: OnceLock<Vec<u8>>,
    note: tokio::sync::Notify,
    /// Its task ended without an answer (a panic): a joiner answers on its own at once.
    abandoned: AtomicBool,
}

impl Answering {
    fn done(&self, reply: &[u8]) {
        let _ = self.reply.set(reply.to_vec());
        self.note.notify_waiters();
    }

    fn abandon(&self) {
        if self.reply.get().is_none() {
            self.abandoned.store(true, Ordering::SeqCst);
            self.note.notify_waiters();
        }
    }

    /// The answer, once given, waiting up to `within_ms` for it.
    async fn wait(&self, within_ms: u64) -> Option<Vec<u8>> {
        let mut deadline = mycelium_core::sim_seam::deadline_ms("authority/cancel-answer-joined", within_ms);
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

impl crate::GossipAgent {
    /// **Cancel a call this gateway dispatched** (identity-and-lifecycle I4): its `call:` term, `c{n}`, is revoked,
    /// the revocation forwarded to the provider the call went to **at once** and recorded on disk beside it (§9 O10);
    /// the provider's answer is the receipt's [`CancelClass`], returned once the revocation is on disk. The receipt
    /// names what each agent answered for itself and nothing above it — see [`CancelClass`].
    /// `Err(CancelRefusal::NotDurable)`: the revocation was forwarded — the call may have been stopped — and is **not
    /// on disk**, so it lasts only as long as the processes that hold it, at most to the call's window; call again.
    /// `Err` otherwise: nothing was revoked or forwarded. A gateway that crashes before the write returns answers
    /// nothing; its revocation is then in no KV after its restart (the module doc's table).
    ///
    /// Only a gateway with `gateway_mint_call_mandates` on holds terms to cancel. Called again for the same term, the
    /// revoke is idempotent and the forward is sent again (joining the term's forward while it still waits for its
    /// receipt, §9 O13). Counted by class in `GET /stats` `call_cancel_receipts`.
    pub async fn cancel_call(&self, term: &str) -> Result<CancelReceipt, CancelRefusal> {
        cancel(&self.task_ctx, term).await
    }
}

/// Test hooks.
#[cfg(test)]
pub(crate) mod test_hooks {
    /// Per gateway node (#1028's review, M5): a dispatch-side revoke's task drops its done signal without sending it, as
    /// a task dropped at shutdown does.
    pub(crate) static DROP_REVOKE_SENDER: std::sync::LazyLock<papaya::HashMap<String, ()>> = std::sync::LazyLock::new(papaya::HashMap::new);

    /// Per gateway node (#1028's review, M1): the `/a2a` cancel's background task panics once its durable write has
    /// returned, before it decides.
    #[cfg(feature = "a2a")]
    pub(crate) static PANIC_AFTER_WRITE: std::sync::LazyLock<papaya::HashMap<String, ()>> = std::sync::LazyLock::new(papaya::HashMap::new);

    /// Every `/a2a` task id a gateway reserved, and the node that reserved it (#1028's review, M2: a test learns the id
    /// a 0.3 or 1.0 unary send was given while the send still runs).
    #[cfg(feature = "a2a")]
    pub(crate) static RESERVED_TASKS: std::sync::LazyLock<papaya::HashMap<String, String>> = std::sync::LazyLock::new(papaya::HashMap::new);

    /// Per gateway node (§9 O17): the cancel answer's bound in milliseconds, in place of `cancel_answer_timeout_ms`.
    pub(crate) static CANCEL_BOUND_MS: std::sync::LazyLock<papaya::HashMap<String, u64>> = std::sync::LazyLock::new(papaya::HashMap::new);

    /// Per provider node: how many cancel-forward requests its `serve` loop has taken from `rpc_rx` (B1's T5: a
    /// request sent on the lane and by the shared path is served once).
    pub(crate) static SERVED: std::sync::LazyLock<papaya::HashMap<String, std::sync::Arc<std::sync::atomic::AtomicU64>>> =
        std::sync::LazyLock::new(papaya::HashMap::new);

    pub(super) fn note_served(node: &crate::node_id::NodeId, admitted: bool) {
        let c = std::sync::Arc::clone(SERVED.pin().get_or_insert_with(node.to_string(), Default::default));
        c.fetch_add(1, std::sync::atomic::Ordering::SeqCst);
        if !admitted {
            let c = std::sync::Arc::clone(SERVED_UNADMITTED.pin().get_or_insert_with(node.to_string(), Default::default));
            c.fetch_add(1, std::sync::atomic::Ordering::SeqCst);
        }
    }

    /// Per provider node (§9 O14, #869's round 2): requests its serve loop took that held no admission from the
    /// provider's check — none should, a promoted exact repeat included.
    pub(crate) static SERVED_UNADMITTED: std::sync::LazyLock<papaya::HashMap<String, std::sync::Arc<std::sync::atomic::AtomicU64>>> =
        std::sync::LazyLock::new(papaya::HashMap::new);

    /// How many requests `node` served without an admission.
    #[cfg_attr(not(feature = "compliance"), allow(dead_code))] // read by `call_cancel_tests`
    pub(crate) fn served_unadmitted(node: &crate::node_id::NodeId) -> u64 {
        SERVED_UNADMITTED.pin().get(&node.to_string()).map_or(0, |c| c.load(std::sync::atomic::Ordering::SeqCst))
    }

    /// How many cancel-forwards `node` has served.
    #[cfg_attr(not(feature = "compliance"), allow(dead_code))] // read by `call_cancel_lane_tests`
    pub(crate) fn served(node: &crate::node_id::NodeId) -> u64 {
        SERVED.pin().get(&node.to_string()).map_or(0, |c| c.load(std::sync::atomic::Ordering::SeqCst))
    }

    /// Per gateway node: forwards are not sent (the receipt answers `DeliveryUnknown`), so a test sees what the KV
    /// path alone does.
    pub(crate) static SUPPRESS_FORWARD: std::sync::LazyLock<papaya::HashMap<String, ()>> = std::sync::LazyLock::new(papaya::HashMap::new);

    pub(super) fn forward_suppressed(node: &crate::node_id::NodeId) -> bool {
        SUPPRESS_FORWARD.pin().contains_key(&node.to_string())
    }

    /// Per gateway node: each forward waits at its start for a permit (a test's way of delaying it until the call has
    /// completed on its own). Closed, it lets every forward by.
    pub(crate) static HOLD_FORWARD: std::sync::LazyLock<papaya::HashMap<String, std::sync::Arc<tokio::sync::Semaphore>>> = std::sync::LazyLock::new(papaya::HashMap::new);

    pub(super) async fn forward_gate(node: &crate::node_id::NodeId) {
        let gate = HOLD_FORWARD.pin().get(&node.to_string()).cloned();
        if let Some(gate) = gate
            && let Ok(permit) = gate.acquire().await
        {
            permit.forget();
        }
    }

    /// Per `/a2a` task id: its send, ending once a cancel has begun, waits here for a permit before it parks its answer
    /// (ER26's round 2: a test orders a cancel's read of the parked answer against the send's arrival). Closed, it lets
    /// the send by.
    #[cfg(feature = "a2a")]
    pub(crate) static HOLD_PARK: std::sync::LazyLock<papaya::HashMap<String, std::sync::Arc<tokio::sync::Semaphore>>> =
        std::sync::LazyLock::new(papaya::HashMap::new);

    /// The `/a2a` task ids whose send has reached [`park_gate`].
    #[cfg(feature = "a2a")]
    pub(crate) static AT_PARK_GATE: std::sync::LazyLock<papaya::HashSet<String>> = std::sync::LazyLock::new(papaya::HashSet::new);

    #[cfg(feature = "a2a")]
    pub(crate) async fn park_gate(task_id: &str) {
        AT_PARK_GATE.pin().insert(task_id.to_string());
        let gate = HOLD_PARK.pin().get(task_id).cloned();
        if let Some(gate) = gate
            && let Ok(permit) = gate.acquire().await
        {
            permit.forget();
        }
    }

    /// The `/a2a` task ids whose send's answer was parked while a cancel ran (ER26's round 1: a test waits for it).
    #[cfg(feature = "a2a")]
    pub(crate) static PARKED_TASKS: std::sync::LazyLock<papaya::HashSet<String>> = std::sync::LazyLock::new(papaya::HashSet::new);

    /// Per gateway node: forwards are sent, and their answers are lost (the receipt answers `DeliveryUnknown`).
    pub(crate) static LOSE_FORWARD_ANSWER: std::sync::LazyLock<papaya::HashMap<String, ()>> = std::sync::LazyLock::new(papaya::HashMap::new);

    /// Per gateway node (§9 O13): the answers of this many attempts are lost, the first ones — the provider acted on
    /// each, and the gateway heard nothing back.
    pub(crate) static LOSE_FIRST_ANSWERS: std::sync::LazyLock<papaya::HashMap<String, std::sync::Arc<std::sync::atomic::AtomicU32>>> =
        std::sync::LazyLock::new(papaya::HashMap::new);

    pub(super) fn answer_lost(node: &crate::node_id::NodeId) -> bool {
        LOSE_FORWARD_ANSWER.pin().contains_key(&node.to_string()) || take_one(&LOSE_FIRST_ANSWERS, node)
    }

    /// Per gateway node (§9 O13): this many attempts are dropped before they leave, the first ones — a send the
    /// outbound queue dropped (#824's probe: the gateway's own queues, full behind a burst of mints).
    pub(crate) static DROP_FIRST_SENDS: std::sync::LazyLock<papaya::HashMap<String, std::sync::Arc<std::sync::atomic::AtomicU32>>> =
        std::sync::LazyLock::new(papaya::HashMap::new);

    pub(super) fn send_dropped(node: &crate::node_id::NodeId) -> bool {
        take_one(&DROP_FIRST_SENDS, node)
    }

    fn take_one(map: &papaya::HashMap<String, std::sync::Arc<std::sync::atomic::AtomicU32>>, node: &crate::node_id::NodeId) -> bool {
        let Some(left) = map.pin().get(&node.to_string()).cloned() else { return false };
        left.fetch_update(std::sync::atomic::Ordering::AcqRel, std::sync::atomic::Ordering::Acquire, |n| n.checked_sub(1)).is_ok()
    }

    /// Per gateway node (§9 O13): when its newest attempt was sent (`hlc.decision_now_ms()`), once the node is in the
    /// map.
    pub(crate) static LAST_ATTEMPT_AT: std::sync::LazyLock<papaya::HashMap<String, std::sync::Arc<std::sync::atomic::AtomicU64>>> =
        std::sync::LazyLock::new(papaya::HashMap::new);

    pub(super) fn note_attempt(node: &crate::node_id::NodeId, at_ms: u64, framed: &bytes::Bytes) {
        if let Some(last) = LAST_ATTEMPT_AT.pin().get(&node.to_string()).cloned() {
            last.fetch_max(at_ms, std::sync::atomic::Ordering::AcqRel);
        }
        if let Some(sent) = SENT_FRAMES.pin().get(&node.to_string()).cloned() {
            let seq = SENT_SEQ.fetch_add(1, std::sync::atomic::Ordering::AcqRel);
            sent.pin().insert(seq, (at_ms, framed.clone()));
        }
    }

    /// Per gateway node (§9 O14): each attempt's send time and the framed bytes it carried, by send order, once the
    /// node is in the map. Lock-free: no row in the lock table.
    #[allow(clippy::type_complexity)]
    pub(crate) static SENT_FRAMES: std::sync::LazyLock<papaya::HashMap<String, std::sync::Arc<papaya::HashMap<u64, (u64, bytes::Bytes)>>>> =
        std::sync::LazyLock::new(papaya::HashMap::new);
    static SENT_SEQ: std::sync::atomic::AtomicU64 = std::sync::atomic::AtomicU64::new(0);

    /// The frames `node`'s attempts carried, in send order.
    #[cfg_attr(not(feature = "compliance"), allow(dead_code))] // read by `call_cancel_tests`
    pub(crate) fn sent_frames(node: &crate::node_id::NodeId) -> Vec<(u64, bytes::Bytes)> {
        let Some(sent) = SENT_FRAMES.pin().get(&node.to_string()).cloned() else { return Vec::new() };
        let mut v: Vec<(u64, (u64, bytes::Bytes))> = sent.pin().iter().map(|(k, v)| (*k, v.clone())).collect();
        v.sort_by_key(|(k, _)| *k);
        v.into_iter().map(|(_, v)| v).collect()
    }

    /// Per gateway node (§9 O14): sign a forward's envelope again once it is this old, in place of
    /// `CANCEL_FORWARD_RESIGN_AFTER_MS`, so a test reaches the re-sign without waiting 270 s.
    pub(crate) static RESIGN_AFTER_MS: std::sync::LazyLock<papaya::HashMap<String, u64>> = std::sync::LazyLock::new(papaya::HashMap::new);

    pub(super) fn resign_after(node: &crate::node_id::NodeId) -> Option<u64> {
        RESIGN_AFTER_MS.pin().get(&node.to_string()).copied()
    }

    /// Per provider node (§9 O14): the cancel serve loop holds the request it took, and takes no other, while this
    /// gate has no permit — the shape of a provider too slow to drain its channel. Opened by adding permits; each pass
    /// takes one and gives it back.
    pub(crate) static HOLD_SERVE: std::sync::LazyLock<papaya::HashMap<String, std::sync::Arc<tokio::sync::Semaphore>>> =
        std::sync::LazyLock::new(papaya::HashMap::new);

    pub(super) async fn serve_gate(node: &crate::node_id::NodeId) {
        let gate = HOLD_SERVE.pin().get(&node.to_string()).cloned();
        if let Some(gate) = gate {
            let _ = gate.acquire().await;
        }
    }

    /// Per provider node (#826's review, F1): how many cancel-forward answers may wait for the work to end at once, in
    /// place of `MAX_CONFIRM_WAITS` (64), so a test reaches the cap with one waiting answer.
    pub(crate) static CONFIRM_WAITS_CAP: std::sync::LazyLock<papaya::HashMap<String, usize>> = std::sync::LazyLock::new(papaya::HashMap::new);

    pub(super) fn over_confirm_cap(node: &crate::node_id::NodeId, waiting: usize) -> bool {
        CONFIRM_WAITS_CAP.pin().get(&node.to_string()).is_some_and(|cap| waiting > *cap)
    }

    /// Per node, once each (#826's confirm round): a panic in the gateway's next forward, or the provider's next answer.
    pub(crate) static PANIC_IN_FORWARD: std::sync::LazyLock<papaya::HashMap<String, ()>> = std::sync::LazyLock::new(papaya::HashMap::new);
    pub(crate) static PANIC_IN_ANSWER: std::sync::LazyLock<papaya::HashMap<String, ()>> = std::sync::LazyLock::new(papaya::HashMap::new);

    /// Per provider node (#956): answer a cancel-forward as a provider that predates `forgotten` does — `not_running`
    /// for a registered call with no stop record, whatever it has evicted — so a test can drive the gateway's own reading
    /// of a repeated forward's `not_running`.
    pub(crate) static ANSWER_AS_PREDATING: std::sync::LazyLock<papaya::HashMap<String, ()>> = std::sync::LazyLock::new(papaya::HashMap::new);

    pub(crate) fn answers_as_predating(node: &crate::node_id::NodeId) -> bool {
        ANSWER_AS_PREDATING.pin().contains_key(&node.to_string())
    }

    pub(super) fn take_panic(map: &papaya::HashMap<String, ()>, node: &crate::node_id::NodeId) -> bool {
        map.pin().remove(&node.to_string()).is_some()
    }

    /// Per gateway node: run once between the `/mcp` table's eviction scan and its removals.
    #[allow(clippy::type_complexity)]
    pub(crate) static AFTER_EVICT_SCAN: std::sync::Mutex<Vec<(String, Box<dyn FnOnce() + Send>)>> = std::sync::Mutex::new(Vec::new());

    pub(super) fn after_evict_scan(node: &crate::node_id::NodeId) {
        let node = node.to_string();
        let hook = {
            let mut hooks = AFTER_EVICT_SCAN.lock().unwrap_or_else(|e| e.into_inner());
            hooks.iter().position(|(n, _)| *n == node).map(|i| hooks.remove(i).1)
        };
        if let Some(hook) = hook {
            hook();
        }
    }

    /// Per gateway node (#958): the time the `/mcp` table stamps its entries with and evicts by, in place of
    /// the monotonic clock, so a test fills the table at one instant and ages it past the window in one step —
    /// however long the fill takes on the machine running it.
    pub(crate) static MCP_TABLE_NOW_MS: std::sync::LazyLock<papaya::HashMap<String, u64>> = std::sync::LazyLock::new(papaya::HashMap::new);

    pub(super) fn mcp_table_now(node: &crate::node_id::NodeId) -> Option<u64> {
        MCP_TABLE_NOW_MS.pin().get(&node.to_string()).copied()
    }

    /// How many calls the `/mcp` table holds (I4, PR 4: the soak asserts it empty once every call has ended).
    #[cfg_attr(not(all(feature = "compliance", feature = "a2a")), allow(dead_code))] // read by `call_soak_tests`
    pub(crate) fn mcp_calls_held(ctx: &crate::agent::TaskCtx) -> usize {
        ctx.call_issuer.mcp_cancels.calls.len()
    }

    /// The handle the `/mcp` table holds for `key`, if any.
    #[cfg_attr(not(feature = "compliance"), allow(dead_code))] // read by `call_cancel_tests`, a `compliance` module
    pub(crate) fn mcp_sink(ctx: &crate::agent::TaskCtx, key: &super::McpCallKey) -> Option<std::sync::Arc<super::CallSink>> {
        ctx.call_issuer.mcp_cancels.calls.pin().get(key).map(|c| std::sync::Arc::clone(&c.sink))
    }
}

#[cfg(test)]
mod tests {

    /// **ER26's round 3: a concurrent cancel's `DeliveryUnknown` does not mask a decisive answer.** Two forwards'
    /// answers are noted after a cancel began — `stopped`, then another cancel's `DeliveryUnknown` — and the cancel
    /// reads `stopped`; with none decisive it reads the newest. Seen failing first on a24e1504, which returned the newest
    /// (`DeliveryUnknown`).
    #[tokio::test]
    async fn a_decisive_forward_answer_is_read_before_a_newer_undecisive_one() {
        let sink = super::CallSink::default();
        sink.note_forwarded(&super::CancelClass::Stopped);
        sink.note_forwarded(&super::CancelClass::DeliveryUnknown);
        assert_eq!(sink.forwarded_class(0, 50).await, Some(super::CancelClass::Stopped));
        assert_eq!(sink.forwarded_class(1, 50).await, Some(super::CancelClass::DeliveryUnknown), "only the answers after `after`");
    }

    /// **ER26's round 3: a call's forward answers are bounded, and a decisive one is kept.** A `stopped` answer, then
    /// forty unknown ones: at most `MAX_FORWARD_ANSWERS` are held, the oldest undecisive dropped, and `stopped` stays.
    #[tokio::test]
    async fn a_calls_forward_answers_are_bounded_and_keep_the_decisive_one() {
        let sink = super::CallSink::default();
        sink.note_forwarded(&super::CancelClass::Stopped);
        for _ in 0..40 {
            sink.note_forwarded(&super::CancelClass::DeliveryUnknown);
        }
        assert!(sink.forwarded.len() <= super::MAX_FORWARD_ANSWERS, "{}", sink.forwarded.len());
        assert_eq!(sink.decisive(), Some(super::CancelClass::Stopped));
        assert_eq!(sink.forwarded_class(0, 50).await, Some(super::CancelClass::Stopped));
    }
    use super::*;

    /// A provider's answers read as their classes, a boundary refusal as `Refused`, and anything else as
    /// `DeliveryUnknown` — never a negative.
    #[test]
    fn a_providers_answer_reads_as_its_class_and_nothing_else_as_a_negative() {
        for class in ["stopped", "stop_requested", "unbounded", "not_running", "forgotten", "not_held"] {
            let c = read_answer(json!({ "v": 1, "class": class }).to_string().as_bytes());
            assert_eq!(c.label(), class);
        }
        assert_eq!(read_answer(br#"{"v":1,"class":"refused","reason":"cancel_not_from_issuer"}"#), CancelClass::Refused("cancel_not_from_issuer".into()));
        assert_eq!(read_answer(br#"{"error":"caller context refused: x","reason":"unsigned"}"#), CancelClass::Refused("unsigned".into()));
        for other in [&b"not json"[..], br#"{"v":1}"#, br#"{"v":1,"class":"exploded"}"#, b"[]"] {
            assert_eq!(read_answer(other), CancelClass::DeliveryUnknown, "{:?}", String::from_utf8_lossy(other));
        }
    }

    /// **#956: a `not_running` answered to a repeated forward is read `Forgotten`, and nothing else is changed.** A
    /// first forward's `not_running` stands; a repeat's — a cancel after the term was revoked, or a re-send — cannot be
    /// told from a stop the provider evicted. `Forgotten` is not decisive, so it never ends a task's forwards or decides
    /// its record. Seen failing first with `read_repeat` planted to return its class unchanged.
    #[test]
    fn a_repeated_forwards_not_running_reads_forgotten_and_nothing_else_changes() {
        assert_eq!(read_repeat(CancelClass::NotRunning, false), CancelClass::NotRunning);
        assert_eq!(read_repeat(CancelClass::NotRunning, true), CancelClass::Forgotten);
        for c in [CancelClass::Stopped, CancelClass::StopRequested, CancelClass::Unbounded, CancelClass::NotRegistered, CancelClass::NotHeld, CancelClass::Forgotten, CancelClass::DeliveryUnknown, CancelClass::NotForwarded, CancelClass::Refused("x".into())] {
            assert_eq!(read_repeat(c.clone(), true), c, "only not_running is re-read");
        }
        assert!(!is_decisive(&CancelClass::Forgotten), "forgotten is not known: it decides nothing");
    }

    /// **§9 O13, as O14 changed it: the re-send schedule.** The gap starts at 500 ms and doubles with each attempt to
    /// [`CANCEL_FORWARD_RETRY_CAP_MS`], never shrinking and never past the cap: attempts leave at 0, 0.5, 1.5 and 3.5 s
    /// — **three inside *F* = 2 s** (four before O14) and four while the receipt waits (ten before) — and the
    /// [`MAX_CANCEL_FORWARD_ATTEMPTS`] (16, 24 before) reach past the default 300 s window, no further than one more
    /// cap. Seen failing first on the flat schedule (`retry_delay_ms` as main had it): the second gap was 500 ms, not
    /// 1 000.
    #[test]
    fn the_resend_schedule_fits_bound_1_and_ends_past_the_default_window() {
        // When attempt k (0-based) leaves, from the first.
        let at = |k: u32| (1..=k).map(retry_delay_ms).sum::<u64>();
        assert_eq!((at(1), at(2), at(3)), (500, 1_500, 3_500), "the gap doubles from 500 ms");
        assert!(at(2) < 2_000 && at(3) >= 2_000, "three attempts inside F = 2 s");
        assert!(at(3) < CANCEL_FORWARD_TIMEOUT_MS && at(4) > CANCEL_FORWARD_TIMEOUT_MS, "four while the receipt waits");
        for sent in 1..64 {
            assert!(retry_delay_ms(sent + 1) >= retry_delay_ms(sent), "the gap never shrinks ({sent})");
            assert!(retry_delay_ms(sent) <= CANCEL_FORWARD_RETRY_CAP_MS, "the gap is bounded ({sent})");
        }
        assert_eq!((retry_delay_ms(6), retry_delay_ms(7)), (16_000, CANCEL_FORWARD_RETRY_CAP_MS));
        assert_eq!(retry_delay_ms(u32::MAX), CANCEL_FORWARD_RETRY_CAP_MS, "the gap is capped, never an overflow");
        let last = at(MAX_CANCEL_FORWARD_ATTEMPTS - 1);
        assert!((300_000..300_000 + CANCEL_FORWARD_RETRY_CAP_MS).contains(&last), "the last attempt at {last} ms");
        assert!(at(MAX_CANCEL_FORWARD_ATTEMPTS - 2) < 300_000, "and no attempt is wasted before it");
    }

    /// **§9 O14: a forward signs its envelope again before the provider would refuse it as stale.** The margin is one
    /// cap gap: no attempt carries an envelope older than 270 s, and one signed at 270 s stays fresh through its own
    /// 5 s wait. Seen failing first with `needs_resign` planted to `false` (an envelope never signed again).
    #[test]
    fn a_forward_signs_again_one_cap_gap_before_the_envelope_goes_stale() {
        let after = CANCEL_FORWARD_RESIGN_AFTER_MS;
        let max_age = super::super::gateway_caller::CALLER_CONTEXT_MAX_AGE_MS;
        assert_eq!(after, max_age - CANCEL_FORWARD_RETRY_CAP_MS);
        assert!(!needs_resign(1_000, 1_000 + after - 1, after), "younger than the margin: the same bytes");
        assert!(needs_resign(1_000, 1_000 + after, after), "at the margin: signed again");
        assert!(needs_resign(1_000, 1_000 + max_age, after), "past the provider's bound: signed again");
        assert!(after + CANCEL_FORWARD_TIMEOUT_MS < max_age, "an attempt's whole wait inside the provider's bound");
        assert!(!needs_resign(5_000, 1_000, after), "a clock read behind the signing is no age");
    }
}
