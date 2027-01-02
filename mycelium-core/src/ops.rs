//! Free operations over [`CoreCtx`] — the implementation behind the Layer-I/II typed
//! handles (`KvHandle`, `MeshHandle`, `SchemaHandle`).
//!
//! These were `agent::helpers` functions over `&TaskCtx` in the full crate; M3 moved them
//! here over `&CoreCtx` so the substrate handles can live in `mycelium-core`. Upper call
//! sites pass `&TaskCtx`, which Deref-coerces to `&CoreCtx`. `emit_signal*`'s former local
//! `rpc_pending` fast-path is now [`CoreCtx::reply_interceptor`](crate::CoreCtx) — the RPC
//! correlation closure the upper service layer registers (mechanism in core; agency above).

use crate::context::CoreCtx;
use crate::framing::{
    CallName,
    dispatch_gossip_send, dispatch_gossip_try_send, make_gossip_update, make_gossip_update_stamped, make_kv_wire_msg,
    sync_entry_from, ForwardHint, Sealed, WireMessage,
};
use crate::local_wait::LocalWait;
use crate::signal::{Boundary, Signal, SignalHandlers, SignalScope};
use crate::store::apply_and_notify;
use bytes::Bytes;
use parking_lot::RwLock;
use std::sync::Arc;

/// The inventory's named RNG streams (§2.2). Declared once so a trace written today and a reader
/// written later cannot disagree about which stream a draw came from.
const NONCE_STREAM: &str = "nonce";
/// The opacity shedding roll's stream — separate from `nonce`, so adding a nonce draw does not
/// move a shedding decision.
const SHED_STREAM: &str = "shed";

/// Checks the boundary and opacity gate, then delivers `signal` locally.
/// `combined_fill` is `max(handler_fill, shard_fill)` — pre-computed by the caller. Whether it was admitted, and whether every receiver was full
/// ([`SignalHandlers::deliver`]).
fn deliver_locally(
    signal_boundary: &RwLock<Boundary>,
    signal_handlers: &SignalHandlers,
    signal: &Signal,
    combined_fill: f32,
    sink: Option<&crate::decision::DecisionSink>,
) -> (bool, bool) {
    if !signal_boundary.read().admits(&signal.scope) {
        // `signal.admission`, refusals only (plan I7): the admitted path is the hot path and records
        // nothing; a refusal is rare and is what a reader asks about.
        if let Some(s) = sink {
            let _ = s.record(admission_record(&signal.kind, format!("{:?}", signal.scope), crate::decision::OutcomeKind::Refusal, "scope_not_admitted", Some(combined_fill)));
        }
        return (false, false);
    }
    let admit = match &signal.scope {
        SignalScope::Individual(_) => true,
        // Boundary-transition announcements are control-plane, not work. Shedding the very
        // signal that says "I'm now shedding" is self-defeating — and it fires *only* when
        // `combined_fill > 0` (under load), the one moment it must get through. A shed here is a
        // permanent miss (the governor emits each transition once), so a local subscriber can miss
        // the transition under load. Exempt them from the probabilistic shed, like `Individual`.
        _ if matches!(
            signal.kind.as_ref(),
            crate::signal::signal_kind::BOUNDARY_OPAQUE
                | crate::signal::signal_kind::BOUNDARY_TRANSPARENT
        ) => true,
        // Nor are Layer III's messages (`signal::never_shed`): shedding one moves no work and costs its proposer a ballot.
        _ if crate::signal::never_shed(&signal.kind) => true,
        _ => combined_fill == 0.0 || crate::sim_seam::rng_f32(SHED_STREAM) >= combined_fill,
    };
    let mut full = false;
    if admit {
        full = signal_handlers.deliver(signal);
    } else {
        signal_handlers.count_drop(&signal.kind, crate::signal::SignalDropDoor::ShedLocal);
        if let Some(s) = sink {
            let _ = s.record(admission_record(&signal.kind, format!("{:?}", signal.scope), crate::decision::OutcomeKind::Deferral, "shed_under_load", Some(combined_fill)));
        }
    }
    (admit, full)
}

/// Local delivery for every emitter, as the receive path delivers (`connection.rs`, the `Signal` arm): a signal the reply
/// interceptor `claimed` is not fanned out, every other one goes through [`deliver_locally`]; either way, a signal this
/// node admits is **evidence of its sender** and writes its quorum evidence ([`apply_quorum_evidence`]) — the receive
/// path writes it for a claimed reply too. A node's own signal delivered to itself is evidence as much as a received
/// one; only the receive path wrote it, so `quorum_persistent` and `last_signal_persistent` missed a node's own
/// emissions unless a peer wrote them back (ER38, R10-10). The WAL hand-off differs only where it must: the reader
/// awaits a queued append, an emitter cannot wait, so it queues with `append_try` — except a control kind's or
/// `rpc.result`'s, which both paths hand off on a spawned task ([`append_evidence_off_caller`]).
fn deliver_here(ctx: &CoreCtx, sig: &Signal, claimed: bool) {
    let admitted = if claimed {
        ctx.signal_boundary.read().admits(&sig.scope)
    } else {
        let handler_fill = ctx.signal_handlers.fill_ratio(&sig.kind);
        let combined = handler_fill.max(crate::framing::gossip_shard_fill(&ctx.gossip_txs));
        let (admitted, full) = deliver_locally(&ctx.signal_boundary, &ctx.signal_handlers, sig, combined, ctx.decision_sink());
        if full { crate::busy::refuse_own(ctx, sig); }
        admitted
    };
    if !admitted {
        return;
    }
    let Some(update) = apply_quorum_evidence(ctx, sig) else { return };
    if let Some(wal) = ctx.wal.get()
        && !append_evidence_off_caller(wal, &sig.kind, &update)
    {
        wal.append_try(sync_entry_from(&update));
    }
    gossip_evidence(ctx, update);
}

/// The quorum evidence of an admitted `sig` — `sys/quorum/{kind}/{sender}` — built and applied to this node's store,
/// **shared by both delivery paths** (the receive path in `connection.rs` and [`deliver_here`]) so they cannot drift.
/// Gated by [`SignalHandlers::quorum_evidence_payload`](crate::signal::SignalHandlers::quorum_evidence_payload) (a
/// worked or asked-about kind, one write per pair per second, the per-kind sender cap); stamped with this node's
/// `default_ttl`. Returns the update **only if the store applied it**: evidence the store's cap refused is neither
/// persisted (a restart would replay what the store declined) nor gossiped as this node's write (ER43's review, S1(b));
/// the store's rate-limited cap warning reports it, and the next signal past the rate limit writes it again. The
/// caller then persists ([`append_evidence_off_caller`] or its own append) and gossips ([`gossip_evidence`]).
pub(crate) fn apply_quorum_evidence(ctx: &CoreCtx, sig: &Signal) -> Option<crate::framing::GossipUpdate> {
    let (key, value) = ctx.signal_handlers.quorum_evidence_payload(&sig.kind, &sig.sender)?;
    let update = make_gossip_update(&ctx.node_id, ctx.default_ttl, key, value, false, &ctx.hlc);
    if crate::store::apply_and_notify_reporting(&ctx.kv_state, &update) == crate::receipt::LocalApplication::Refused {
        return None;
    }
    count_local_write(false);
    Some(update)
}

/// For a control kind, and for `rpc.result` (the kind the lane's replies ride; B1, PR 2): hands the evidence append to
/// the WAL **on a spawned task** and returns `true`, so the caller — a connection reader, or an emitter — never waits
/// for it (B1, M4: under `flush` the next control frame would wait FIFO behind every record queued on the shared WAL
/// channel). Not `append_try`: a full queue would drop the record and count a dropped append. Bounded by the evidence
/// rate limit. `false` for any other kind, or outside a runtime: the caller appends itself.
pub(crate) fn append_evidence_off_caller(
    wal:    &Arc<crate::persistence::WalHandle>,
    kind:   &str,
    update: &crate::framing::GossipUpdate,
) -> bool {
    if !(crate::control_lane::is_control_kind(kind) || kind == crate::signal::signal_kind::RPC_RESULT) {
        return false;
    }
    let Ok(rt) = tokio::runtime::Handle::try_current() else { return false };
    let (wal, entry) = (Arc::clone(wal), sync_entry_from(update));
    rt.spawn(async move { let _ = wal.append(entry).await; });
    true
}

/// Gossips applied quorum evidence as this node's write — signed under `[tls]` like every local write (#611's review,
/// finding 2).
pub(crate) fn gossip_evidence(ctx: &CoreCtx, update: crate::framing::GossipUpdate) {
    dispatch_gossip_try_send(
        &ctx.gossip_txs, crate::framing::local_kv_wire_msg(ctx, update),
        ctx.node_id.id_hash(), ForwardHint::All, &ctx.kv_state.dropped_frames,
    );
}

/// A `signal.admission` record from the values `deliver_locally` already had — the fill it was handed
/// (sampled by the caller) and the signal's kind and scope; no clock, no draw of its own.
fn admission_record(kind: &str, scope: String, outcome: crate::decision::OutcomeKind, reason: &str, combined_fill: Option<f32>) -> crate::decision::DecisionRecord {
    use crate::decision::{DecisionRecord, InputSnapshot, Provenance};
    let rec = DecisionRecord::new("signal.admission", 1, "signal", outcome, reason)
        .target(kind)
        .input(InputSnapshot::new("the signal's scope", scope, Provenance::Supplied))
        .no_parent()
        .no_effect();
    match combined_fill {
        Some(fill) => rec.input(InputSnapshot::new("combined fill (handlers, shards)", format!("{fill:.2}"), Provenance::Sampled)),
        None => rec,
    }
}

/// `signal.admission` for a signal that **arrived** and is not delivered here: it is for a group this node is not in
/// (`shed_at` is `None`), or it was shed at this fill. A group's signals pass through nodes outside it all the time, and
/// any member chooses their kind and group, so these are recorded as repeating
/// ([`DecisionSink::record_repeating`](crate::decision::DecisionSink::record_repeating)), their text cut. One for
/// another node is being forwarded and refused by nobody: no record. Without a sink this returns at once.
pub(crate) fn note_not_delivered(ctx: &CoreCtx, kind: &str, scope: &SignalScope, shed_at: Option<f32>) {
    use crate::decision::{cut, OutcomeKind, RepeatKey};
    let Some(sink) = ctx.decision_sink() else { return };
    let group;
    let about = match scope {
        SignalScope::Individual(_) => return,
        SignalScope::Cluster => "Cluster",
        SignalScope::Group(name) => { group = format!("Group({})", cut(name)); &group }
        SignalScope::Groups(names) => {
            // Only as many names as the cut leaves room for.
            let some: Vec<&str> = names.iter().take(crate::decision::REPEAT_TEXT_BYTES / 2).map(|n| cut(n)).collect();
            group = format!("Groups({})", some.join(", "));
            &group
        }
    };
    let (outcome, reason) = match shed_at {
        None => (OutcomeKind::Refusal, "scope_not_admitted"),
        Some(_) => (OutcomeKind::Deferral, "shed_under_load"),
    };
    let key = RepeatKey { rule: "signal.admission", reason, target: kind, about };
    let _ = sink.record_repeating(key, crate::sim_seam::mono_now_ns(), || {
        admission_record(cut(kind), cut(about).to_string(), outcome, reason, shed_at)
    });
}

/// Generates a nonce, marks it seen, delivers locally (boundary + opacity checks),
/// encodes the wire frame, and routes to the correct gossip shard via `try_send`.
pub fn emit_signal(
    ctx:     &CoreCtx,
    kind:    Arc<str>,
    scope:   SignalScope,
    payload: Bytes,
) -> bool {
    let hint = own_hint(ctx, &scope);
    emit_signal_hinted(ctx, kind, scope, payload, hint, 0, None, false)
}

/// The hint of a signal this node emits: one to a single node names a process if it leaves by relays, and if none is known the node asks now.
fn own_hint(ctx: &CoreCtx, scope: &SignalScope) -> ForwardHint {
    match scope {
        SignalScope::Individual(peer) if *peer != ctx.node_id => {
            if known_process(ctx, peer).is_none() && !link_stands(ctx, peer) { ask_process(ctx, peer, false); }
            ForwardHint::Own(peer.clone(), CallName::AsKnown, None, None)
        }
        _ => forward_hint(scope),
    }
}

/// [`emit_signal`] for a request to `target` whose caller waits `wait_ms`: with no route for it, it is held no longer
/// than that ([`ForwardHint::Own`]). `name` as for [`emit_request`]: a copy sent again names its process on the
/// straight road too, whose next one would take it for a first. A best-effort send otherwise; [`emit_request`] is the one that waits for room.
pub fn emit_signal_while_awaited(ctx: &CoreCtx, kind: Arc<str>, target: crate::node_id::NodeId, payload: Bytes, wait_ms: u64, name: CallName) -> bool {
    let until = crate::sim_seam::mono_now_ns().saturating_add(wait_ms.saturating_mul(1_000_000));
    let hint = ForwardHint::Own(target.clone(), name, Some(until), None);
    let nonce = crate::busy::correlation_nonce(&payload);
    let to = match name { CallName::Again(process) => process, _ => 0 };
    emit_signal_hinted(ctx, kind, SignalScope::Individual(target), payload, hint, to, nonce, true)
}

/// [`emit_signal`] to one node, **for the process that sent what this answers**: a reply, a vote, a promise. Its next process, which
/// asked for nothing, refuses it. `process` is the [`Signal::process`] of what is answered.
pub fn emit_answer(ctx: &CoreCtx, kind: Arc<str>, target: crate::node_id::NodeId, process: u64, payload: Bytes) -> bool {
    let hint = ForwardHint::Individual(target.clone());
    emit_back(ctx, kind, target, process, payload, hint)
}

/// [`emit_answer`] for the reply to a request: a link may be opened to the caller for it ([`ForwardHint::Reply`]). Not for a vote, or every voter of
/// a large fleet would dial the proposer.
pub fn emit_reply(ctx: &CoreCtx, kind: Arc<str>, target: crate::node_id::NodeId, process: u64, payload: Bytes) -> bool {
    let hint = ForwardHint::Reply(target.clone());
    emit_back(ctx, kind, target, process, payload, hint)
}

fn emit_back(ctx: &CoreCtx, kind: Arc<str>, target: crate::node_id::NodeId, process: u64, payload: Bytes, hint: ForwardHint) -> bool {
    let scope = SignalScope::Individual(target.clone());
    if target == ctx.node_id { return emit_signal(ctx, kind, scope, payload); }
    // It named no process, as no node of this version does: answered only if its name is known. No question goes out for it and nothing is held, or made-up
    // senders would flood the fleet and take the room of this node's own signals.
    let process = if process != 0 { process } else {
        match known_process(ctx, &target) {
            Some(known) => known,
            None => {
                ctx.transport_bounds.individual_drops.note(crate::bounds::IndividualDoor::Unnamed, 1, &target);
                return false;
            }
        }
    };
    emit_signal_hinted(ctx, kind, scope, payload, hint, process, None, false)
}

/// The name of `peer`'s process as far as this node knows: what it was told, or the peer's record. Under `[tls]` a record the peer did not sign is
/// absent, and counted.
pub fn known_process(ctx: &CoreCtx, peer: &crate::node_id::NodeId) -> Option<u64> {
    let key = format!("{}{peer}", crate::signal::kv_ns::PROCESS);
    let value = ctx.kv_state.store.pin().get(key.as_str()).and_then(|e| e.data.clone());
    if let Some(value) = value
        && let Some((name, started, signature)) = crate::process::parse_record(&value)
        && ctx.names.would_record(peer, name, started)
        && process_record_holds(ctx, peer, &value, name, started, signature)
    {
        ctx.names.recorded(peer, name, started);
    }
    ctx.names.of(peer)
}

#[cfg(feature = "tls")]
fn process_record_holds(ctx: &CoreCtx, peer: &crate::node_id::NodeId, value: &Bytes, name: u64, started: u64, signature: Option<&str>) -> bool {
    use crate::sig;
    let Some(tls) = ctx.tls.get() else { return true };
    if ctx.names.is_unread(peer, value) { return false; }
    // Its key may be a moment behind its record: absent until then, and nothing is wrong with the record.
    let keys = ctx.trusted_public_keys(peer);
    if keys.is_empty() { return false; }
    let payload = crate::process::record_payload(peer.as_str(), name, started);
    let holds = signature.and_then(|s| sig::Signature::from_base64(s).ok())
        .is_some_and(|s| sig::verify(&sig::domain::IDENTITY_PROCESS, tls.fleet(), &keys, &payload, &s).is_ok());
    if !holds { ctx.names.note_unread(peer, value.clone()); }
    holds
}

#[cfg(not(feature = "tls"))]
fn process_record_holds(_: &CoreCtx, _: &crate::node_id::NodeId, _: &Bytes, _: u64, _: u64, _: Option<&str>) -> bool { true }

/// The value of this node's own record `sys/process/{node}`; signed under `[tls]`, so that no other member can write it.
pub fn process_record(ctx: &CoreCtx) -> Bytes {
    let record = ctx.names.record();
    #[cfg(feature = "tls")]
    if let Some(tls) = ctx.tls.get()
        && let Some((name, started, _)) = crate::process::parse_record(record.as_bytes())
        && let Ok(s) = crate::sig::sign(&crate::sig::domain::IDENTITY_PROCESS, tls.fleet(), &crate::sig::SecretKey::ed25519(&tls.signing_key()),
            &crate::process::record_payload(ctx.node_id.as_str(), name, started))
    {
        return Bytes::from(format!("{record} {}", s.to_base64()));
    }
    Bytes::from(record)
}

/// Looks for the name of `peer`'s process once more, for a frame that is held until it is known: in its record, and by another question.
pub fn seek_process(ctx: &CoreCtx, peer: &crate::node_id::NodeId) {
    if known_process(ctx, peer).is_none() { ask_process(ctx, peer, false); }
}

/// Asks `peer` which process it is, unless a question to it is open.
pub(crate) fn ask_process(ctx: &CoreCtx, peer: &crate::node_id::NodeId, waits: bool) {
    if !ctx.names.may_ask(peer, waits) { return; }
    ctx.names.asked.fetch_add(1, std::sync::atomic::Ordering::Relaxed);
    emit_signal_hinted(ctx, Arc::from(crate::process::PROCESS_ASK), SignalScope::Individual(peer.clone()), Bytes::new(), ForwardHint::Individual(peer.clone()), 0, None, false);
}

/// Whether a call to `peer` can go straight at once: its data writer holds a connection.
fn link_stands(ctx: &CoreCtx, peer: &crate::node_id::NodeId) -> bool {
    ctx.control_lane.data_writers().pin().get(peer)
        .is_some_and(|e| e.is_live() && e.connected.load(std::sync::atomic::Ordering::Acquire) && !e.backing_off.load(std::sync::atomic::Ordering::Acquire))
}

/// **The process a call to `peer` names**, chosen before the call is signed: the one this node knows; or, where no direct link stands and the
/// call may need relays, the peer's answer to a question, awaited `wait_ms` at most. Without either the call goes straight or not at all.
///
/// **Under `[tls]` it asks also where a link stands**: such a call can be refused for want of this node's key and be sent again, and a second copy has to name the process
/// the first was for. Once for each peer whose record has not come yet.
pub async fn name_for_call(ctx: &CoreCtx, peer: &crate::node_id::NodeId, wait_ms: u64) -> CallName {
    // What can be said at once, before any clock is read: most calls end here, whether or not the name is known, and a recording holds the same
    // for them either way.
    #[cfg(feature = "tls")]
    let goes_again = ctx.tls.get().is_some();
    #[cfg(not(feature = "tls"))]
    let goes_again = false;
    let at_once = || match known_process(ctx, peer) {
        _ if *peer == ctx.node_id => Some(CallName::StraightOnly),
        Some(name) => Some(CallName::Process(name)),
        None => (!goes_again && link_stands(ctx, peer)).then_some(CallName::StraightOnly),
    };
    if let Some(name) = at_once() { return name; }
    let started = crate::sim_seam::mono_now_ns();
    loop {
        let waited = u64::try_from(crate::sim_seam::mono_since(started).as_millis()).unwrap_or(u64::MAX);
        if waited >= wait_ms { return CallName::StraightOnly; }
        ask_process(ctx, peer, true);
        // The answer, the record or a link: whichever is there first is seen at the next look.
        crate::sim_seam::sleep_ms("process/name", (wait_ms - waited).clamp(1, 10)).await;
        if let Some(name) = at_once() { return name; }
    }
}

/// `to`: the process it is for, on every road; 0 for a call, which the shard names if it leaves by relays (`hint`). `nonce`: a call's, its correlation
/// nonce ([`busy`](crate::busy)); any other frame draws one. `call`: this node's own call made it. Bytes that it only passes on, a hosted component's for
/// instance, may say that they are one, and are not ([`Signal::straight`]).
#[allow(clippy::too_many_arguments)] // one frame's
fn emit_signal_hinted(ctx: &CoreCtx, kind: Arc<str>, scope: SignalScope, payload: Bytes, hint: ForwardHint, to: u64, nonce: Option<u64>, call: bool) -> bool {
    let nonce = nonce.unwrap_or_else(|| crate::sim_seam::rng_u64_from(NONCE_STREAM, 1));
    let ts = crate::seen::now_ms();
    ctx.seen.mark_and_check(nonce, ts);
    let sig = Signal {
        kind: Arc::clone(&kind), scope: scope.clone(),
        payload, sender: ctx.node_id.clone(), nonce, process: ctx.names.mine(), named: 0, straight: call,
    };
    // Co-located rpc.result / bulk.result: the upper-registered interceptor claims the
    // reply (fires the waiting oneshot) and we skip the signal_handlers fan-out.
    let nonce_claimed = match ctx.reply_interceptor.as_ref() {
        Some(claim) => claim(&sig),
        None => false,
    };
    deliver_here(ctx, &sig, nonce_claimed);
    #[cfg(feature = "metrics")]
    {
        let scope_label = scope_label(&sig.scope);
        metrics::counter!("gossip_signals_emitted_total", "scope" => scope_label).increment(1);
    }
    let queued = dispatch_gossip_try_send(
        &ctx.gossip_txs,
        WireMessage::Signal { ttl: ctx.default_ttl, nonce, from: sig.process, to, sender: ctx.node_id.clone(), scope: sig.scope.clone(), kind: sig.kind.clone(), payload: sig.payload.clone(), hlc_seq: None },
        ctx.node_id.id_hash(), hint, &ctx.kv_state.dropped_frames,
    );
    if !queued {
        note_unqueued(ctx, &kind, &sig.scope);
    }
    queued
}

/// [`emit_signal`] for an Individual frame of a **control kind** (B1, [`crate::control_lane`]): the frame
/// is encoded **once**; that copy goes by the shared path exactly as `emit_signal` sends it, and the
/// **same bytes** — the same nonce, so the receiver's seen-set drops whichever copy is second — are
/// offered to the control lane toward `target`.
///
/// `frame` says what the frame is: a request (its kind must be a control kind), or the `rpc.result` reply
/// to a request this node received (that request's kind must be one, and the reply goes to its sender). A
/// frame that may not ride the lane ([`crate::control_lane::may_carry`]), or is over
/// [`CONTROL_LANE_MAX_FRAME_BYTES`](crate::control_lane::CONTROL_LANE_MAX_FRAME_BYTES), goes by the
/// shared path only, counted `refused`. Nothing on the receive path calls this: a relay never puts a
/// frame it received on a lane (D7).
pub fn emit_signal_control(
    ctx:          &CoreCtx,
    kind:         Arc<str>,
    target:       crate::node_id::NodeId,
    payload:      Bytes,
    frame_of:     crate::control_lane::ControlFrame<'_>,
) -> crate::control_lane::ControlSend {
    use crate::control_lane::{ControlFrame, LaneVerdict, CONTROL_LANE_MAX_FRAME_BYTES};
    // A request's is the call's, as in [`emit_request`].
    let nonce = matches!(frame_of, ControlFrame::Request | ControlFrame::RequestFor(_)).then_some(&payload).and_then(|p| crate::busy::correlation_nonce(p))
        .unwrap_or_else(|| crate::sim_seam::rng_u64_from(NONCE_STREAM, 1));
    let ts = crate::seen::now_ms();
    ctx.seen.mark_and_check(nonce, ts);
    let scope = SignalScope::Individual(target.clone());
    let sig = Signal {
        kind: Arc::clone(&kind), scope: scope.clone(),
        payload, sender: ctx.node_id.clone(), nonce, process: ctx.names.mine(), named: 0, straight: false,
    };
    let nonce_claimed = match ctx.reply_interceptor.as_ref() {
        Some(claim) => claim(&sig),
        None => false,
    };
    deliver_here(ctx, &sig, nonce_claimed);
    #[cfg(feature = "metrics")]
    metrics::counter!("gossip_signals_emitted_total", "scope" => scope_label(&scope)).increment(1);
    // In two copies both name the process. With no name known the frame goes in one: by the lane if it takes it, else by the shared path. The
    // question goes out beside it, so that the next one has a name.
    let to = match frame_of {
        crate::control_lane::ControlFrame::ReplyTo(request) if request.process != 0 => request.process,
        crate::control_lane::ControlFrame::RequestFor(name) => name,
        _ => known_process(ctx, &target).unwrap_or(0),
    };
    let named = to != 0 || target == ctx.node_id;
    if !named { ask_process(ctx, &target, true); }
    let frame = crate::codec::wire_to_bytes(&WireMessage::Signal {
        ttl: ctx.default_ttl, nonce, from: sig.process, to, sender: ctx.node_id.clone(), scope: scope.clone(),
        kind: Arc::clone(&sig.kind), payload: sig.payload, hlc_seq: None,
    });
    let by_lane = |frame: Bytes| if target == ctx.node_id {
        // Addressed to this node: delivered above, nothing to carry.
        LaneVerdict::Unavailable
    } else if !crate::control_lane::may_carry(&kind, frame_of, &target) || frame.len() > CONTROL_LANE_MAX_FRAME_BYTES {
        let n = ctx.control_lane.stats.refused.fetch_add(1, std::sync::atomic::Ordering::Relaxed);
        if n == 0 || (n + 1).is_multiple_of(64) {
            tracing::warn!(%kind, bytes = frame.len(), refused = n + 1, "a frame the control lane does not carry: sent by the shared path only");
        }
        LaneVerdict::Refused
    } else {
        ctx.control_lane.send(ctx, &target, frame, matches!(frame_of, crate::control_lane::ControlFrame::ReplyTo(_)))
    };
    let first = (!named).then(|| by_lane(frame.clone()));
    let shared = if first == Some(LaneVerdict::Sent) { false } else {
        let hint = if named { forward_hint(&scope) } else { ForwardHint::Own(target.clone(), CallName::StraightOnly, None, None) };
        let shared = crate::framing::dispatch_encoded_try_send(
            &ctx.gossip_txs, &kind, frame.clone(), ctx.node_id.id_hash(), hint, &ctx.kv_state.dropped_frames,
        );
        // The shared copy not queued: counted whatever the lane does with its own (the lane counts its own losses).
        if !shared { note_unqueued(ctx, &kind, &scope); }
        shared
    };
    let lane = first.unwrap_or_else(|| by_lane(frame));
    crate::control_lane::ControlSend { shared, lane }
}

/// **Test-only:** requests now waiting in [`emit_request`] for room in a full queue toward a target, by the target's
/// `NodeId` string — so a test can see, by structure, that a request waits rather than was dropped (#864).
#[cfg(any(test, feature = "test-frame-filter", feature = "test-support"))]
#[doc(hidden)]
pub static TEST_REQUESTS_WAITING: std::sync::LazyLock<papaya::HashMap<String, Arc<std::sync::atomic::AtomicU64>>> =
    std::sync::LazyLock::new(papaya::HashMap::new);

/// Counts a request waiting for room toward `target` while it lives (test builds only).
struct WaitingMark(#[cfg(any(test, feature = "test-frame-filter", feature = "test-support"))] Option<Arc<std::sync::atomic::AtomicU64>>);

impl WaitingMark {
    fn new(_target: &crate::node_id::NodeId) -> Self {
        #[cfg(any(test, feature = "test-frame-filter", feature = "test-support"))]
        {
            let c = TEST_REQUESTS_WAITING.pin().get_or_insert_with(_target.to_string(), Default::default).clone();
            c.fetch_add(1, std::sync::atomic::Ordering::SeqCst);
            Self(Some(c))
        }
        #[cfg(not(any(test, feature = "test-frame-filter", feature = "test-support")))]
        Self()
    }
}

impl Drop for WaitingMark {
    fn drop(&mut self) {
        #[cfg(any(test, feature = "test-frame-filter", feature = "test-support"))]
        if let Some(c) = self.0.take() { c.fetch_sub(1, std::sync::atomic::Ordering::SeqCst); }
    }
}

/// Await `wait`, marked as a request waiting for room toward `target` while it runs (the test hook above).
async fn waiting<F: std::future::Future>(target: &crate::node_id::NodeId, wait: F) -> F::Output {
    let _mark = WaitingMark::new(target);
    wait.await
}

/// How [`emit_request`] sent a request (#864, `docs/design/gateway-own-flood.md`).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum RequestSend {
    /// Addressed to this node: delivered here, inside `emit_signal`; no queue was involved.
    Local,
    /// In the target's own data writer queue — at once, or after `waited` for room. Not a delivery: the writer can still lose it (a failed write, its backoff), and the target can.
    Handed { waited: bool },
    /// Given to a gossip shard instead: there is no live data writer to the target, or (`unconnected`) there is one
    /// without a connected socket — in its reconnect backoff, or not yet connected — where it drops whatever it
    /// dequeues. The shard routes it as any Individual frame, by a direct route or by relays, and its hand-off to a
    /// writer can still drop it.
    ViaShard { unconnected: bool },
    /// No queue took it within the wait: **nothing left this node**. The one negative a requester may answer.
    NotSent,
}

/// [`emit_signal`] for a **request this node sends on its own behalf** to one `target` (`rpc_call_framed`, #864): the
/// frame is offered to the target's data writer **directly, awaiting room** for at most `wait_ms`, rather than
/// through a shard whose hand-off drops it when that writer's queue is full. Only the requester's own task waits:
/// no shard worker and no other emitter is held. With no live, connected writer to the target (Q4) the frame goes
/// through a shard as before — awaiting room in the shard's queue, within the same wait — and is counted by the
/// caller. A frame neither queue took within `wait_ms` is [`RequestSend::NotSent`]. The wait runs on the timer seam;
/// the first offer to each queue goes through the channel seam, an awaited one does not (as `send_counted`).
///
/// A removed member is no data-path target (closure plan C5): its frame goes to the shard, which does not send it.
///
/// `name`: the process it names if it leaves by relays, from [`name_for_call`], and the one its envelope is signed for. `sealed`: the payload relays are
/// given in place of `payload`, which is not signed ([`Sealed`]).
pub async fn emit_request(
    ctx:     &CoreCtx,
    kind:    Arc<str>,
    target:  crate::node_id::NodeId,
    payload: Bytes,
    wait_ms: u64,
    name:    CallName,
    sealed:  Option<Sealed>,
) -> RequestSend {
    let scope = SignalScope::Individual(target.clone());
    if target == ctx.node_id {
        // Delivered here, inside `emit_signal_hinted`: there is no queue to wait for. Under the call's nonce, as below, or another could be
        // given this node under that.
        let nonce = crate::busy::correlation_nonce(&payload);
        emit_signal_hinted(ctx, kind, scope.clone(), payload, forward_hint(&scope), 0, nonce, true);
        return RequestSend::Local;
    }
    // The frame's nonce is the call's, so that a refusal names the one and no other ([`busy`](crate::busy)).
    let nonce = crate::busy::correlation_nonce(&payload).unwrap_or_else(|| crate::sim_seam::rng_u64_from(NONCE_STREAM, 1));
    let ts = crate::seen::now_ms();
    ctx.seen.mark_and_check(nonce, ts);
    // What `emit_signal` does before its dispatch, unchanged: the interceptor, then local delivery (which, for a frame
    // addressed elsewhere, only records the boundary's refusal).
    let sig = Signal { kind: Arc::clone(&kind), scope: scope.clone(), payload, sender: ctx.node_id.clone(), nonce, process: ctx.names.mine(), named: 0, straight: true };
    let nonce_claimed = match ctx.reply_interceptor.as_ref() {
        Some(claim) => claim(&sig),
        None => false,
    };
    deliver_here(ctx, &sig, nonce_claimed);
    let to = match name { CallName::Again(process) => process, _ => 0 };
    let frame = crate::codec::wire_to_bytes(&WireMessage::Signal {
        ttl: ctx.default_ttl, nonce, from: sig.process, to, sender: ctx.node_id.clone(), scope: scope.clone(),
        kind: Arc::clone(&kind), payload: sig.payload, hlc_seq: None,
    });
    // The same signal with the signed payload in it, for the process it was signed for.
    let sealed = sealed.zip(match name { CallName::Process(p) | CallName::Again(p) => Some(p), _ => None }).map(|(payload, to)| {
        let (ttl, from, sender, scope, kind) = (ctx.default_ttl, sig.process, ctx.node_id.clone(), scope.clone(), Arc::clone(&kind));
        Sealed::new(move || crate::codec::wire_to_bytes(&WireMessage::Signal {
            ttl, nonce, from, to, sender: sender.clone(), scope: scope.clone(), kind: Arc::clone(&kind), payload: payload.bytes(), hlc_seq: None,
        }))
    });
    let sent = offer_request(ctx, &kind, &target, frame, wait_ms, name, sealed).await;
    if sent == RequestSend::NotSent {
        ctx.signal_handlers.count_drop(&kind, crate::signal::SignalDropDoor::OutboundUnqueued);
    }
    // A request no queue took was not emitted (#865's review, 6).
    #[cfg(feature = "metrics")]
    if sent != RequestSend::NotSent {
        metrics::counter!("gossip_signals_emitted_total", "scope" => scope_label(&scope)).increment(1);
    }
    sent
}

/// [`emit_request`]'s offer of the encoded `frame`: the target's connected writer, else a shard. **One deadline bounds
/// every wait** (#865's review, 2): `wait_ms` from the first offer, so a writer that closes mid-wait (an eviction, a
/// roots change, an abort) leaves the shard fallback only the time that is left, never a fresh `wait_ms`.
async fn offer_request(
    ctx:     &CoreCtx,
    kind:    &Arc<str>,
    target:  &crate::node_id::NodeId,
    frame:   Bytes,
    wait_ms: u64,
    name:    CallName,
    sealed:  Option<Sealed>,
) -> RequestSend {
    use crate::outbound::RoomVerdict;
    use crate::sim_seam::ChanVerdict;
    let started = crate::sim_seam::mono_now_ns();
    let left_ms = || wait_ms.saturating_sub(u64::try_from(crate::sim_seam::mono_since(started).as_millis()).unwrap_or(u64::MAX));
    // The writer's sender and whether it holds a socket, read and released before any wait (no guard across an await).
    let writer = if ctx.removed.is_node_removed(target) {
        None
    } else {
        ctx.control_lane.data_writers().pin().get(target)
            .filter(|e| e.is_live())
            .map(|e| (e.tx.clone(), e.connected.load(std::sync::atomic::Ordering::Acquire)))
    };
    let unconnected = match writer {
        Some((tx, true)) => {
            let stream = format!("writer/request/{target}");
            match tx.try_send_counted(&stream, frame.clone()) {
                ChanVerdict::Sent => return RequestSend::Handed { waited: false },
                ChanVerdict::Full => match waiting(target, tx.send_counted_until(frame.clone(), crate::sim_seam::sleep_ms("rpc-request-room", left_ms()))).await {
                    RoomVerdict::Sent => return RequestSend::Handed { waited: true },
                    RoomVerdict::GaveUp => return RequestSend::NotSent,
                    // The writer stopped while this waited (idled out, evicted): the shard respawns one.
                    RoomVerdict::Closed => false,
                },
                ChanVerdict::Closed => false,
            }
        }
        Some((_, false)) => true,
        None => false,
    };
    let shard = crate::framing::shard_for_key(kind, ctx.gossip_txs.len());
    let until = started.saturating_add(wait_ms.saturating_mul(1_000_000));
    let item = (frame, ctx.node_id.id_hash(), ForwardHint::Own(target.clone(), name, Some(until), sealed));
    match ctx.gossip_txs.try_send_counted(shard, &crate::framing::gossip_stream(shard), item.clone()) {
        ChanVerdict::Sent => RequestSend::ViaShard { unconnected },
        ChanVerdict::Closed => RequestSend::NotSent,
        ChanVerdict::Full => match waiting(target, ctx.gossip_txs.send_counted_until(shard, item, crate::sim_seam::sleep_ms("rpc-request-room", left_ms()))).await {
            RoomVerdict::Sent => RequestSend::ViaShard { unconnected },
            RoomVerdict::GaveUp | RoomVerdict::Closed => RequestSend::NotSent,
        },
    }
}

/// Like [`emit_signal`] but stamps an HLC sequence number for ordered delivery.
pub fn emit_signal_ordered(
    ctx:     &CoreCtx,
    kind:    Arc<str>,
    scope:   SignalScope,
    payload: Bytes,
) -> bool {
    let nonce   = crate::sim_seam::rng_u64_from(NONCE_STREAM, 1);
    let ts      = crate::seen::now_ms();
    let hlc_seq = ctx.hlc.tick();
    ctx.seen.mark_and_check(nonce, ts);
    let sig = Signal {
        kind: Arc::clone(&kind), scope: scope.clone(),
        payload, sender: ctx.node_id.clone(), nonce, process: ctx.names.mine(), named: 0, straight: false,
    };
    let nonce_claimed = match ctx.reply_interceptor.as_ref() {
        Some(claim) => claim(&sig),
        None => false,
    };
    deliver_here(ctx, &sig, nonce_claimed);
    let hint = own_hint(ctx, &sig.scope);
    let queued = dispatch_gossip_try_send(
        &ctx.gossip_txs,
        WireMessage::Signal {
            ttl: ctx.default_ttl, nonce, from: sig.process, to: 0, sender: ctx.node_id.clone(),
            scope: sig.scope.clone(), kind: sig.kind.clone(), payload: sig.payload.clone(), hlc_seq: Some(hlc_seq),
        },
        ctx.node_id.id_hash(), hint, &ctx.kv_state.dropped_frames,
    );
    if !queued {
        note_unqueued(ctx, &kind, &sig.scope);
    }
    queued
}

/// Like [`emit_signal`] but awaits gossip channel capacity instead of dropping.
///
/// The reply interceptor runs here as in [`emit_signal`] and [`emit_signal_ordered`]: a co-located
/// `rpc.result` / `bulk.result` sent through this emitter reaches the caller waiting on it. It did not
/// until the #647 review — the interceptor (then the `rpc_pending` fast path) was given to the other two
/// emitters only, so such a reply went to the fan-out, where no caller listens.
pub async fn emit_signal_async(
    ctx:     &CoreCtx,
    kind:    Arc<str>,
    scope:   SignalScope,
    payload: Bytes,
) -> bool {
    let nonce = crate::sim_seam::rng_u64_from(NONCE_STREAM, 1);
    let ts = crate::seen::now_ms();
    ctx.seen.mark_and_check(nonce, ts);
    let sig = Signal {
        kind: Arc::clone(&kind), scope: scope.clone(),
        payload: payload.clone(), sender: ctx.node_id.clone(), nonce, process: ctx.names.mine(), named: 0, straight: false,
    };
    let nonce_claimed = match ctx.reply_interceptor.as_ref() {
        Some(claim) => claim(&sig),
        None => false,
    };
    deliver_here(ctx, &sig, nonce_claimed);
    let hint = own_hint(ctx, &scope);
    let queued = dispatch_gossip_send(
        &ctx.gossip_txs,
        WireMessage::Signal { ttl: ctx.default_ttl, nonce, from: sig.process, to: 0, sender: ctx.node_id.clone(), scope, kind: Arc::clone(&kind), payload, hlc_seq: None },
        ctx.node_id.id_hash(), hint, &ctx.kv_state.dropped_frames,
    ).await;
    if !queued {
        note_unqueued(ctx, &kind, &sig.scope);
    }
    queued
}

/// A signal this node emitted and no gossip shard took: counted by its kind and door, and, for an `Individual` frame of a
/// node that is not stopping, among the frames nothing repairs ([`crate::bounds::IndividualDoor`]).
fn note_unqueued(ctx: &CoreCtx, kind: &str, scope: &SignalScope) {
    ctx.signal_handlers.count_drop(kind, crate::signal::SignalDropDoor::OutboundUnqueued);
    if let SignalScope::Individual(target) = scope
        && *target != ctx.node_id
        && !ctx.gossip_txs.is_stopping()
    {
        ctx.transport_bounds.individual_drops.note(crate::bounds::IndividualDoor::ShardFull.of(crate::process::about_names(kind.as_bytes())), 1, target);
    }
}

fn forward_hint(scope: &SignalScope) -> ForwardHint {
    match scope {
        SignalScope::Cluster           => ForwardHint::All,
        SignalScope::Group(name)      => ForwardHint::Group(Arc::clone(name)),
        SignalScope::Individual(peer) => ForwardHint::Individual(peer.clone()),
        SignalScope::Groups(_)        => ForwardHint::All,
    }
}

#[cfg(feature = "metrics")]
fn scope_label(scope: &SignalScope) -> &'static str {
    match scope {
        SignalScope::Cluster        => "system",
        SignalScope::Group(_)      => "group",
        SignalScope::Individual(_) => "node",
        SignalScope::Groups(_)     => "groups",
    }
}

/// Why a node configured to persist established nothing: its log opens in `start()`.
const LOG_NOT_OPEN: &str = "persistence is configured and its log is not open: the node is not started";

// ── KV primitives usable from typed sub-handles ───────────────────────────────

/// Returns the current value for `key`, or `None` if absent or tombstoned.
pub fn kv_get(ctx: &CoreCtx, key: &str) -> Option<Bytes> {
    ctx.kv_state.store.pin().get(key).and_then(|e| e.data.clone())
}

/// Subscribes to changes for `key`.
pub fn kv_subscribe(ctx: &CoreCtx, key: impl Into<Arc<str>>) -> tokio::sync::watch::Receiver<Option<Bytes>> {
    crate::store::subscribe_key_watch(&ctx.kv_state, key.into())
}

/// Subscribes to any write touching keys under `prefix`.
pub fn kv_subscribe_prefix(ctx: &CoreCtx, prefix: impl Into<Arc<str>>) -> tokio::sync::watch::Receiver<u64> {
    crate::store::subscribe_prefix_watch(&ctx.kv_state, prefix.into())
}

/// Per-subscriber variant: fires only when the prefix matches AND `predicate(&key)` is true.
pub fn kv_subscribe_prefix_with_predicate<P, F>(
    ctx:       &CoreCtx,
    prefix:    P,
    predicate: F,
) -> tokio::sync::watch::Receiver<u64>
where
    P: Into<Arc<str>>,
    F: Fn(&str) -> bool + Send + Sync + 'static,
{
    use std::sync::atomic::Ordering;
    let prefix_arc: Arc<str> = prefix.into();
    let (tx, rx) = tokio::sync::watch::channel(0u64);
    let entry = crate::store::PrefixPredicateWatcher {
        prefix:    prefix_arc,
        predicate: Arc::new(predicate),
        tx:        Arc::new(tx),
    };
    let id = ctx.kv_state.next_pred_watcher_id.fetch_add(1, Ordering::Relaxed);
    ctx.kv_state.prefix_predicate_watchers.pin().insert(id, entry);
    rx
}

/// Returns all live key-value pairs whose key starts with `prefix`.
pub fn kv_scan_prefix(ctx: &CoreCtx, prefix: &str) -> Vec<(Arc<str>, Bytes)> {
    crate::store::scan_kv_prefix(&ctx.kv_state, prefix)
}

/// Rejects a write whose `key + value` cannot fit a single gossip frame. Accepting it
/// would apply locally (and WAL) but never propagate: the per-peer writer cannot frame
/// it and anti-entropy skips entries that don't fit — silent permanent divergence.
/// Returns `true` (= reject) after a `warn!`; callers surface it as `false` ("not queued").
fn reject_oversized_write(key: &str, value_len: usize) -> bool {
    let size = key.len() + value_len;
    if size <= crate::framing::MAX_KV_WRITE_BYTES {
        return false;
    }
    tracing::warn!(
        key, size, limit = crate::framing::MAX_KV_WRITE_BYTES,
        "kv write rejected: key + value cannot fit a gossip frame and would silently \
         diverge; use the bulk transport (bulk_call / bulk_serve) for large payloads"
    );
    true
}

/// Count a write this node applied to its own store: `gossip_kv_deletes_total` for a tombstone, else
/// `gossip_kv_writes_total`. Called where the write is applied — by the verbs here, and by every writer that applies to
/// the store directly (the gateway's `kv_write`, the soft-state registrations, consensus, the mailbox, opacity…), so
/// the two counters count every local write and nothing else: not inbound gossip, not a replay, and not a write the store
/// refused at its cap where the writer reads the refusal — a fire-and-forget writer that does not (ER43's *not built*)
/// counts a refused live write too (engineering review 2026-11-26, §9, R27; `deprecations.md` §191).
#[doc(hidden)]
pub fn count_local_write(tombstone: bool) {
    #[cfg(feature = "metrics")]
    if tombstone {
        metrics::counter!("gossip_kv_deletes_total").increment(1);
    } else {
        metrics::counter!("gossip_kv_writes_total").increment(1);
    }
    #[cfg(not(feature = "metrics"))]
    let _ = tombstone;
}

/// Stores `value` under `key`, applies locally, queues WAL (try-send), gossips (try-send).
///
/// Returns `false` without applying anything if `key.len() + value.len()` exceeds
/// [`MAX_KV_WRITE_BYTES`](crate::framing::MAX_KV_WRITE_BYTES) — such a write cannot be
/// encoded into one gossip frame and would otherwise diverge silently — and `false`, with nothing
/// appended or gossiped, when the store's live-entry cap refused it (engineering review ER43).
pub fn kv_set(ctx: &CoreCtx, key: Arc<str>, value: Bytes) -> bool {
    kv_set_reporting(ctx, key, value).0
}

/// [`kv_set`], also answering the **local-application** rung of the write: `Applied`, or `Superseded`
/// when the key already held a value with a newer stamp and LWW kept it (an entry stamped ahead of
/// this node's clock), or `Refused` when the live-entry cap refused it — then nothing is appended or
/// gossiped and the `bool` is `false` (ER43). `None` when the write was refused before anything was applied (oversized). The
/// same path as `kv_set` — no await, no extra draw — for a caller that must not say it replaced a value
/// it did not replace (the schedule's `last` entry, ER2). It claims no rung above local application.
#[must_use]
pub fn kv_set_reporting(ctx: &CoreCtx, key: Arc<str>, value: Bytes) -> (bool, Option<crate::receipt::LocalApplication>) {
    if reject_oversized_write(&key, value.len()) {
        return (false, None);
    }
    let stamp = ctx.hlc.tick();
    kv_set_at(ctx, key, value, stamp)
}

/// [`kv_set`] **over whatever the key holds**, an entry stamped ahead of this node's clock included, by a stamp just past it.
/// For a record only this node may write, which it must be able to put right: one stamped while its own clock ran ahead, or
/// planted by a member with a stamp to come, would otherwise stand until that time.
#[cfg(feature = "tls")]
pub fn kv_set_over(ctx: &CoreCtx, key: Arc<str>, value: Bytes) -> bool {
    if reject_oversized_write(&key, value.len()) {
        return false;
    }
    let held = ctx.kv_state.store.pin().get(&key).map_or(0, |e| e.timestamp);
    let stamp = ctx.hlc.tick().max(held.saturating_add(1));
    kv_set_at(ctx, key, value, stamp).0
}

fn kv_set_at(ctx: &CoreCtx, key: Arc<str>, value: Bytes, stamp: u64) -> (bool, Option<crate::receipt::LocalApplication>) {
    let update = make_gossip_update_stamped(&ctx.node_id, ctx.default_ttl, key, value, false, stamp);
    // Apply first, then persist: the store is never behind the WAL, so a writer-side
    // snapshot scan always contains every record the writer has been handed
    // (persistence.rs durability invariant 1).
    let application = crate::store::apply_and_notify_reporting(&ctx.kv_state, &update);
    // A write this node's own store refused is neither appended nor gossiped (engineering review ER43): the WAL
    // would replay it here after a restart, and a peer would hold what its origin does not.
    if application == crate::receipt::LocalApplication::Refused {
        return (false, Some(application));
    }
    if let Some(wal) = ctx.wal.get() {
        wal.append_try(sync_entry_from(&update));
    }
    #[cfg(feature = "metrics")]
    metrics::counter!("gossip_kv_writes_total").increment(1);
    let tls = ctx.tls.get().map(Arc::as_ref);
    let msg = make_kv_wire_msg(update, ctx.node_id.id_hash(), tls);
    let queued = dispatch_gossip_try_send(
        &ctx.gossip_txs, msg,
        ctx.node_id.id_hash(), ForwardHint::All, &ctx.kv_state.dropped_frames,
    );
    (queued, Some(application))
}

/// Writes `value` under `key`, applies locally, appends to WAL, awaits gossip capacity.
///
/// Returns `false` without applying anything if `key.len() + value.len()` exceeds
/// [`MAX_KV_WRITE_BYTES`](crate::framing::MAX_KV_WRITE_BYTES), and `false` with nothing appended or
/// gossiped when the store's live-entry cap refused it — see [`kv_set`].
pub async fn kv_set_async(ctx: &CoreCtx, key: Arc<str>, value: Bytes) -> bool {
    if reject_oversized_write(&key, value.len()) {
        return false;
    }
    let update = make_gossip_update(&ctx.node_id, ctx.default_ttl, key, value, false, &ctx.hlc);
    // Apply first, then persist (persistence.rs durability invariant 1): awaiting the
    // Flush-mode ack *before* applying left a window in which the writer's threshold
    // snapshot scanned a store without this write and then truncated its WAL record.
    // A write the store refused is neither appended nor gossiped (ER43).
    if crate::store::apply_and_notify_reporting(&ctx.kv_state, &update) == crate::receipt::LocalApplication::Refused {
        return false;
    }
    if let Some(wal) = ctx.wal.get()
        && let Err(e) = wal.append(sync_entry_from(&update)).await
    {
        // The public `set_async`/`delete_async` return the gossip-queue bool, not durability;
        // surfacing per-write durability is the contracts plan's PR 2/3. Until then the
        // failure must at least be legible (Run 61 finding: it was silently discarded).
        tracing::warn!(key = %update.key, error = %e, "kv write applied but its WAL append was not acknowledged as written");
    }
    #[cfg(feature = "metrics")]
    metrics::counter!("gossip_kv_writes_total").increment(1);
    let tls = ctx.tls.get().map(Arc::as_ref);
    let msg = make_kv_wire_msg(update, ctx.node_id.id_hash(), tls);
    dispatch_gossip_send(
        &ctx.gossip_txs, msg,
        ctx.node_id.id_hash(), ForwardHint::All, &ctx.kv_state.dropped_frames,
    ).await
}

/// Count and log a receipt write's wait for the log if it was slow (#1149). One that ran out was counted and logged by the
/// log's own handle; timed through the clock seam, so a recorded run replays the decision.
fn note_answered(
    wal: &crate::persistence::WalHandle, wait: LocalWait, key: &str, started_ns: u64, answer: &std::io::Result<()>,
) {
    if answer.as_ref().err().and_then(crate::persistence::wait_ran_out).is_none() {
        wal.waits().completed(wait, key, crate::sim_seam::mono_since(started_ns));
    }
}

/// Write `value` under `key` **and return what it established** — the contracts axis' write path
/// (item 1 PR 2; `docs/design/contracts-receipts.md`).
///
/// Unlike [`kv_set_async`], whose `bool` is the gossip-queue result, this reports the receipt:
/// the local-application rung (`Applied`/`Superseded` under LWW) and the local-sync rung
/// (`OnDisk` / `Buffered` / `Failed` / `Unknown` / `NotConfigured`). It does **not** claim any rung above:
/// nothing here establishes that a peer holds the operation.
///
/// **It answers within two bounds** (#1152): the log's (`wal_ack_timeout_ms`), after which the durability is `Unknown` and
/// the record may still be written; and room in a gossip shard's (`gossip_room_timeout_ms`), after which
/// `queued_for_gossip` is `false` and anti-entropy carries the value.
///
/// A write the store's live-entry cap refuses is [`ReceiptError::StoreFull`](crate::receipt::ReceiptError::StoreFull): nothing applied, appended or
/// gossiped (engineering review ER43 — it was `Ok` with `application: Refused`, appended and gossiped).
///
/// `stamp` re-submits a **pre-stamped** update: a retry must reuse its first attempt's HLC rather
/// than tick a fresh one (D11), or the same operation would rank differently under LWW on every
/// attempt. `None` stamps a new one.
pub async fn kv_set_with_receipt(
    ctx: &CoreCtx,
    op: crate::receipt::OperationId,
    attempt: crate::receipt::AttemptId,
    key: Arc<str>,
    value: Bytes,
    stamp: Option<u64>,
) -> Result<crate::receipt::WriteReceipt, crate::receipt::ReceiptError> {
    use crate::receipt::{content_hash, LocalDurability, ReceiptError, WriteReceipt};

    if reject_oversized_write(&key, value.len()) {
        return Err(ReceiptError::Rejected(format!(
            "key + value exceeds MAX_KV_WRITE_BYTES ({} bytes)",
            crate::framing::MAX_KV_WRITE_BYTES
        )));
    }

    let hash = content_hash(&key, &value, false);
    let update = match stamp {
        Some(ts) => make_gossip_update_stamped(&ctx.node_id, ctx.default_ttl, Arc::clone(&key), value, false, ts),
        None => make_gossip_update(&ctx.node_id, ctx.default_ttl, Arc::clone(&key), value, false, &ctx.hlc),
    };
    let ts = update.timestamp;

    // Apply first, then persist (persistence.rs durability invariant 1).
    let application = crate::store::apply_and_notify_reporting(&ctx.kv_state, &update);
    // ER43: a write this node's own store refused climbs no further — not handed to the WAL (a receipt would name a
    // local-sync rung for a value the node does not hold, and a restart would replay it), not gossiped (a peer would
    // hold what its origin refused) — and is answered by name, never `Ok`.
    if application == crate::receipt::LocalApplication::Refused {
        return Err(ReceiptError::StoreFull { key, cap: ctx.kv_state.max_store_entries });
    }

    // `append_acked`, never `append`: in `Async`/`Os` the latter is a `try_send` that returns `Ok`
    // even when the queue is full or the writer is gone, so a receipt built on it would claim the
    // bytes reached the operating system when they may never have left this process (review,
    // 2026-09-15). The acknowledgement is of the *write*; whether it was also synced depends on the
    // mode, which is what separates `OnDisk` from `Buffered`.
    let local_durability = match ctx.wal.get() {
        // Configured and not open (a node that was never started): nothing was written, and "not configured" would say
        // nothing was promised.
        None if ctx.config.persistence.is_some() => LocalDurability::Failed(LOG_NOT_OPEN.into()),
        None => LocalDurability::NotConfigured,
        Some(wal) => {
            let started = crate::sim_seam::mono_now_ns();
            let acked = wal.append_acked(sync_entry_from(&update)).await;
            note_answered(wal, LocalWait::WalAck, &key, started, &acked);
            match acked {
                Ok(()) => match ctx.config.persistence.as_ref().map(|p| p.sync_mode) {
                    Some(crate::config::SyncMode::Flush) => LocalDurability::OnDisk,
                    _ => LocalDurability::Buffered,
                },
                Err(e) => LocalDurability::from_append_error(&e),
            }
        }
    };

    #[cfg(feature = "metrics")]
    metrics::counter!("gossip_kv_writes_total").increment(1);
    // The rung actually reached, by its own stable tag. Without this the durability *distribution*
    // is invisible in aggregate: a receipt reports per response, and an operator running `Async`
    // has no way to see how much of their traffic is settling at `buffered` rather than `on_disk`.
    // `tag()` is the vocabulary the gateway JSON and both SDKs already share, so there is one set
    // of names, and it is a closed set of five.
    #[cfg(feature = "metrics")]
    metrics::counter!("mycelium_kv_receipts_total", "local_durability" => local_durability.tag())
        .increment(1);
    let tls = ctx.tls.get().map(Arc::as_ref);
    let msg = make_kv_wire_msg(update, ctx.node_id.id_hash(), tls);
    let queued = dispatch_gossip_send(&ctx.gossip_txs, msg, ctx.node_id.id_hash(), ForwardHint::All, &ctx.kv_state.dropped_frames).await;

    Ok(WriteReceipt::new(op, attempt, key, hash, ts, application)
        .with_local_durability(local_durability)
        .queued(queued))
}

/// Write `value` under `key` **only if it can be made durable first** — the contracts axis' strong
/// path (item 1 PR 3; `docs/design/contracts-receipts.md` §2.1, §2.2).
///
/// The ordering is deliberately the reverse of every other write site: **persist → apply → gossip**.
/// `append_sync` forces an `fdatasync` in every [`SyncMode`](crate::config::SyncMode), and only when
/// it returns does the value become visible locally or reach a peer. A caller that receives
/// [`ReceiptError::DurabilityNotEstablished`](crate::receipt::ReceiptError::DurabilityNotEstablished) therefore knows something the ordinary path can never
/// tell it: **nothing became visible at this node** — no reader saw it, no subscriber fired, nothing
/// gossiped.
///
/// **The wait is bounded** (`wal_ack_timeout_ms`, #1152), and a sync that has not answered by then is refused the same way:
/// not established. Its record is with the log and may still be written, so the paragraph below is about it too.
///
/// **That holds until this node restarts, not after.** The refusal says the attempt applied nothing; it
/// does not say the record is absent from disk. Its frame may be whole in `wal.bin`: when the write
/// succeeded and the sync failed, and — since the WAL's writer commits a batch under one write and one
/// sync (identity-and-lifecycle §9 O11) — when a *later* record's write in the same batch tore, which
/// fails every member of the batch, the complete frames before the tear included. The writer's
/// repairing snapshot carries such a frame into `snapshot.bin` (it merges the WAL tail), and a restart
/// replays it, so the value can appear here after a restart without this call having succeeded
/// (`regression_an_unsynced_record_still_replays`,
/// `a_write_torn_inside_a_batch_fails_every_member_and_nothing_lands_behind_it`).
///
/// Persist-first is admissible here *only* because the snapshot merges the WAL tail before
/// truncating (D8): a record fsynced before the caller applied it cannot be discarded. That
/// dependency is pinned by `regression_snapshot_retains_wal_record_acked_before_local_apply` and
/// `regression_writer_threshold_snapshot_right_after_ack_keeps_write`; if either fails, this
/// ordering is no longer admissible.
///
/// A node with **no persistence configured** is refused outright rather than answered with a
/// receipt that claims nothing: the caller asked for durability as a contract, and a node that
/// cannot provide it must say so (posture rule 3(i) — prevention requested by the caller).
///
/// A write the store's live-entry cap would refuse is [`ReceiptError::StoreFull`](crate::receipt::ReceiptError::StoreFull), decided **before** the WAL is
/// touched: the write holds a live-entry slot ([`store::reserve_slot`](crate::store::reserve_slot)) from before its
/// sync to its apply, so the record synced is the one applied (engineering review ER43 and its review, S1).
pub async fn kv_set_requiring_sync(
    ctx: &CoreCtx,
    op: crate::receipt::OperationId,
    attempt: crate::receipt::AttemptId,
    key: Arc<str>,
    value: Bytes,
    stamp: Option<u64>,
) -> Result<crate::receipt::WriteReceipt, crate::receipt::ReceiptError> {
    use crate::receipt::{content_hash, LocalDurability, ReceiptError, WriteReceipt};

    if reject_oversized_write(&key, value.len()) {
        return Err(ReceiptError::Rejected(format!(
            "key + value exceeds MAX_KV_WRITE_BYTES ({} bytes)",
            crate::framing::MAX_KV_WRITE_BYTES
        )));
    }

    let Some(wal) = ctx.wal.get() else {
        let persistence_configured = ctx.config.persistence.is_some();
        return Err(ReceiptError::DurabilityNotEstablished {
            persistence_configured,
            reason: if persistence_configured { LOG_NOT_OPEN } else { "no WAL is attached to this node" }.to_string(),
        });
    };

    let hash = content_hash(&key, &value, false);
    let update = match stamp {
        Some(ts) => make_gossip_update_stamped(&ctx.node_id, ctx.default_ttl, Arc::clone(&key), value, false, ts),
        None => make_gossip_update(&ctx.node_id, ctx.default_ttl, Arc::clone(&key), value, false, &ctx.hlc),
    };
    let ts = update.timestamp;

    // 0. ER43 (and its review, S1): a slot is held for this record **before** the WAL sees it, until its apply —
    // persist-first would otherwise fsync a record the store then declines (another write taking the last slot during
    // the sync), which a restart replays while the other, acknowledged one is lost. A write the cap refuses now is
    // refused before the WAL is touched.
    let slot = match crate::store::reserve_slot(&ctx.kv_state, &update) {
        crate::store::Reserve::Refused => return Err(ReceiptError::StoreFull { key, cap: ctx.kv_state.max_store_entries }),
        crate::store::Reserve::Held(r) => Some(r),
        crate::store::Reserve::NotNeeded => None,
    };

    // 1. Durable first. Nothing is visible yet: no store entry, no notification, no frame.
    let started = crate::sim_seam::mono_now_ns();
    let synced = wal.append_sync_before_apply(sync_entry_from(&update)).await;
    note_answered(wal, LocalWait::WalSync, &key, started, &synced);
    if let Err(e) = synced {
        // A record the log was never handed is in neither the store nor the log: nothing can replay.
        let reason = match crate::persistence::wait_ran_out(&e) {
            Some(w) if !w.handed_over => w.to_string(),
            _ => format!("{e}; a written-but-unsynced record may still replay after a restart"),
        };
        return Err(ReceiptError::DurabilityNotEstablished { persistence_configured: true, reason });
    }

    #[cfg(any(test, feature = "test-support"))]
    wal.after_sync_point(&key).await;

    // 2. Now apply — into the slot held since step 0 — and 3. gossip. The WAL-tail merge is what makes this ordering safe.
    let application = match &slot {
        Some(held) => crate::store::apply_and_notify_reserved(&ctx.kv_state, &update, held),
        None => crate::store::apply_and_notify_reporting(&ctx.kv_state, &update),
    };
    drop(slot);
    // Not reached while a slot is held (the cap is not asked again) or when there is no cap; kept so an outcome the
    // store adds later is never answered as written.
    if application == crate::receipt::LocalApplication::Refused {
        return Err(ReceiptError::StoreFull { key, cap: ctx.kv_state.max_store_entries });
    }

    #[cfg(feature = "metrics")]
    metrics::counter!("gossip_kv_writes_total").increment(1);
    // Always `on_disk` here — this path returns a receipt only after the sync returned. The two
    // refusals above never reach it, which is the point: a required-sync write that did not
    // establish durability applied nothing, so there is no receipt to count.
    #[cfg(feature = "metrics")]
    metrics::counter!("mycelium_kv_receipts_total", "local_durability" => LocalDurability::OnDisk.tag())
        .increment(1);
    let tls = ctx.tls.get().map(Arc::as_ref);
    let msg = make_kv_wire_msg(update, ctx.node_id.id_hash(), tls);
    let queued = dispatch_gossip_send(&ctx.gossip_txs, msg, ctx.node_id.id_hash(), ForwardHint::All, &ctx.kv_state.dropped_frames).await;

    Ok(WriteReceipt::new(op, attempt, key, hash, ts, application)
        .with_local_durability(LocalDurability::OnDisk)
        .queued(queued))
}

/// Tombstones `key` **at the stamp of the record this node holds**, provided that record is still the one the caller
/// observed (`observed`, its timestamp): applies locally, queues WAL (try-send), gossips (try-send). Returns `false`,
/// writing nothing, when nothing live is held under `key` or the held record is not the observed one.
///
/// Under last-writer-wins a tombstone at a record's own stamp removes that record (an equal-stamp tombstone wins) and
/// nothing written after it — so this can never produce a tombstone newer than the record held, and a newer write,
/// here or still in flight, beats it. What a node that does not own a key deletes with (post-360 row K2's residue
/// collection), since it may not have seen the owner's latest write.
pub fn kv_delete_held(ctx: &CoreCtx, key: Arc<str>, observed: u64) -> bool {
    let held = ctx.kv_state.store.pin().get(key.as_ref()).and_then(|e| e.data.as_ref().map(|_| e.timestamp));
    if held != Some(observed) {
        return false;
    }
    let update = crate::framing::make_gossip_update_stamped(&ctx.node_id, ctx.default_ttl, key, Bytes::new(), true, observed);
    apply_and_notify(&ctx.kv_state, &update);
    count_local_write(true);
    if let Some(wal) = ctx.wal.get() {
        wal.append_try(sync_entry_from(&update));
    }
    let tls = ctx.tls.get().map(Arc::as_ref);
    let msg = make_kv_wire_msg(update, ctx.node_id.id_hash(), tls);
    dispatch_gossip_try_send(
        &ctx.gossip_txs, msg,
        ctx.node_id.id_hash(), ForwardHint::All, &ctx.kv_state.dropped_frames,
    )
}

/// **Not a general write.** Public only because the layer above (`mycelium`) re-asserts its own `sys/ae-tally/` keys
/// with it before its connections come up; hidden from the docs for that reason.
///
/// Writes `value` under `key` (or tombstones it, `value: None`) **on this node only**: applied and handed to the
/// WAL, never gossiped. Anti-entropy carries it from there. For a write made before the node's connections are up,
/// where a gossip fan-out to a bootstrap peer not yet listening would put the writer into backoff.
#[doc(hidden)]
pub fn kv_write_local(ctx: &CoreCtx, key: Arc<str>, value: Option<Bytes>) {
    let tombstone = value.is_none();
    let update = make_gossip_update(&ctx.node_id, ctx.default_ttl, key, value.unwrap_or_default(), tombstone, &ctx.hlc);
    // A write the store refused is not appended (ER43): a restart would replay what the node never held.
    if crate::store::apply_and_notify_reporting(&ctx.kv_state, &update) == crate::receipt::LocalApplication::Refused {
        return;
    }
    count_local_write(tombstone);
    if let Some(wal) = ctx.wal.get() {
        wal.append_try(sync_entry_from(&update));
    }
}

/// Tombstones `key`, applies locally, queues WAL (try-send), gossips (try-send).
pub fn kv_delete(ctx: &CoreCtx, key: Arc<str>) -> bool {
    let update = make_gossip_update(&ctx.node_id, ctx.default_ttl, key, Bytes::new(), true, &ctx.hlc);
    // Apply first, then persist: the store is never behind the WAL, so a writer-side
    // snapshot scan always contains every record the writer has been handed
    // (persistence.rs durability invariant 1).
    apply_and_notify(&ctx.kv_state, &update);
    if let Some(wal) = ctx.wal.get() {
        wal.append_try(sync_entry_from(&update));
    }
    #[cfg(feature = "metrics")]
    metrics::counter!("gossip_kv_deletes_total").increment(1);
    let tls = ctx.tls.get().map(Arc::as_ref);
    let msg = make_kv_wire_msg(update, ctx.node_id.id_hash(), tls);
    dispatch_gossip_try_send(
        &ctx.gossip_txs, msg,
        ctx.node_id.id_hash(), ForwardHint::All, &ctx.kv_state.dropped_frames,
    )
}

/// Tombstones `key`, applies locally, appends to WAL, awaits gossip capacity.
pub async fn kv_delete_async(ctx: &CoreCtx, key: Arc<str>) -> bool {
    let update = make_gossip_update(&ctx.node_id, ctx.default_ttl, key, Bytes::new(), true, &ctx.hlc);
    // Apply first, then persist (persistence.rs durability invariant 1): awaiting the
    // Flush-mode ack *before* applying left a window in which the writer's threshold
    // snapshot scanned a store without this write and then truncated its WAL record.
    apply_and_notify(&ctx.kv_state, &update);
    if let Some(wal) = ctx.wal.get()
        && let Err(e) = wal.append(sync_entry_from(&update)).await
    {
        // The public `set_async`/`delete_async` return the gossip-queue bool, not durability;
        // surfacing per-write durability is the contracts plan's PR 2/3. Until then the
        // failure must at least be legible (Run 61 finding: it was silently discarded).
        tracing::warn!(key = %update.key, error = %e, "kv write applied but its WAL append was not acknowledged as written");
    }
    #[cfg(feature = "metrics")]
    metrics::counter!("gossip_kv_deletes_total").increment(1);
    let tls = ctx.tls.get().map(Arc::as_ref);
    let msg = make_kv_wire_msg(update, ctx.node_id.id_hash(), tls);
    dispatch_gossip_send(
        &ctx.gossip_txs, msg,
        ctx.node_id.id_hash(), ForwardHint::All, &ctx.kv_state.dropped_frames,
    ).await
}

/// Returns live members of `group` from Layer I KV (`grp/{group}/`).
pub fn group_members_ctx(ctx: &CoreCtx, group: &str) -> Vec<crate::node_id::NodeId> {
    let prefix = crate::signal::grp_prefix(group);
    kv_scan_prefix(ctx, &prefix)
        .into_iter()
        .filter_map(|(key, _)| {
            key.strip_prefix(&prefix)
                .and_then(|s| s.parse::<crate::node_id::NodeId>().ok())
        })
        .collect()
}

#[cfg(test)]
mod delivery_shed_tests {
    use super::*;
    use crate::node_id::NodeId;
    use crate::signal::signal_kind;
    use std::time::Duration;

    fn sig(kind: &str, scope: SignalScope, sender: NodeId) -> Signal {
        Signal { kind: Arc::from(kind), scope, payload: Bytes::new(), sender, nonce: 1, process: 0, named: 0, straight: true }
    }

    /// Regression for the opacity-governor flake (`test_manage_opacity_gate_vetoes_then_library_overrides`,
    /// flaky Runs 27–36): the governor's own `BOUNDARY_OPAQUE` announcement is `System`-scoped and was
    /// subject to the probabilistic local shed in `deliver_locally`. Under gossip backpressure
    /// (`combined_fill > 0`) the single emission could be dropped from *local* delivery — the "I'm now
    /// shedding" signal shed by the shedding mechanism. At `combined_fill == 1.0` the shed is
    /// deterministic (`fastrand::f32()` is in `[0,1)`, never `>= 1.0`), so this pins the fix.
    #[test]
    fn boundary_transition_signals_are_never_locally_shed() {
        let node = NodeId::new("127.0.0.1", 9000).unwrap();
        let boundary = RwLock::new(Boundary::new(node.clone()));
        let handlers = SignalHandlers::new(Duration::from_secs(60));

        let mut opaque_rx = handlers.register_with_capacity(Arc::from(signal_kind::BOUNDARY_OPAQUE), 4);
        let mut clear_rx  = handlers.register_with_capacity(Arc::from(signal_kind::BOUNDARY_TRANSPARENT), 4);
        let mut work_rx   = handlers.register_with_capacity(Arc::from("work"), 4);

        // Sanity: an ordinary Cluster-scoped signal IS shed deterministically at fill 1.0.
        deliver_locally(&boundary, &handlers, &sig("work", SignalScope::Cluster, node.clone()), 1.0, None);
        assert!(work_rx.try_recv().is_err(), "ordinary Cluster signal is shed at fill 1.0");

        // The fix: boundary-transition control signals must still be delivered locally at fill 1.0.
        deliver_locally(&boundary, &handlers, &sig(signal_kind::BOUNDARY_OPAQUE, SignalScope::Cluster, node.clone()), 1.0, None);
        assert!(opaque_rx.try_recv().is_ok(),
            "BOUNDARY_OPAQUE must be delivered locally even at fill 1.0 (control signals are not load-shed)");

        deliver_locally(&boundary, &handlers, &sig(signal_kind::BOUNDARY_TRANSPARENT, SignalScope::Cluster, node.clone()), 1.0, None);
        assert!(clear_rx.try_recv().is_ok(),
            "BOUNDARY_TRANSPARENT must be delivered locally even at fill 1.0");
    }

    /// I7's gate for admission: with a sink, the same signals are delivered or shed exactly as
    /// without one (the draw is unchanged — at fill 1.0 the shed is deterministic, at 0.0 there is
    /// none), a shed and a boundary refusal are recorded with their typed reasons, and an admitted
    /// signal records nothing (the hot path).
    #[test]
    fn admission_records_refusals_and_sheds_only_and_changes_no_delivery() {
        use crate::decision::{DecisionSink, OutcomeKind};
        let node = NodeId::new("127.0.0.1", 9001).unwrap();
        let boundary = RwLock::new(Boundary::new(node.clone()));
        let handlers = SignalHandlers::new(Duration::from_secs(60));
        let mut work_rx = handlers.register_with_capacity(Arc::from("work"), 8);
        let sink = DecisionSink::default();

        deliver_locally(&boundary, &handlers, &sig("work", SignalScope::Cluster, node.clone()), 0.0, Some(&sink));
        assert!(work_rx.try_recv().is_ok(), "admitted at fill 0.0, with a sink as without");
        assert_eq!(sink.stats().recorded, 0, "an admission records nothing");

        deliver_locally(&boundary, &handlers, &sig("work", SignalScope::Cluster, node.clone()), 1.0, Some(&sink));
        assert!(work_rx.try_recv().is_err(), "shed at fill 1.0, with a sink as without");
        let other = NodeId::new("127.0.0.1", 9002).unwrap();
        deliver_locally(&boundary, &handlers, &sig("work", SignalScope::Group(Arc::from("not-mine")), other), 0.0, Some(&sink));
        assert!(work_rx.try_recv().is_err(), "a group this node is not in is not admitted");

        let got = sink.drain();
        let v: Vec<(&str, OutcomeKind, &str)> = got.iter().map(|r| (r.rule.as_str(), r.outcome, r.reason.as_str())).collect();
        assert_eq!(v, [("signal.admission", OutcomeKind::Deferral, "shed_under_load"), ("signal.admission", OutcomeKind::Refusal, "scope_not_admitted")]);
        assert_eq!(got[0].target.as_deref(), Some("work"));
        assert!(!crate::decision::attributable(&got[0]), "the fill is sampled: unattributable under replay, by its own record");
    }
}
