//! **The gateway's half of a `call:` mandate** (identity-and-lifecycle I4, PR 2): the mint, the records it writes,
//! the revoke, the re-assertion of a checkpoint another member wrote over, and the collector of the `call/` and
//! `grant/` key families.
//!
//! # The mint
//!
//! With `gateway_mint_call_mandates` on, every protected call the gateway dispatches (`gateway_rpc_call_with_mandate`,
//! the one dispatch path of every gateway door) carries, in its envelope's second mandate slot (`cm`), a mandate the
//! gateway issues **to itself** for that one call (D-6): scope `call:c{n}` where `n` is the envelope's id, issuer and
//! holder `node:{self}`, the one operation of the call, a window of `call_mandate_ttl_secs`. Beside it go its
//! possession proof (over the call's operation, resource and RFC 8785 arguments digest — derived by the provider's
//! own [`derive_call`](super::provider_enforcement::derive_call), so the two cannot disagree) and its first
//! revocation checkpoint (sequence 1, nothing revoked). The provider establishes it from what the envelope carries,
//! with no round trip.
//!
//! The order is the plan's: the gateway's preflight has decided (a refused call never reaches the dispatch); the mint
//! is drawn inside framing, once the envelope's id is known; then **the call is on the gateway's disk**, one synced entry of its own
//! journal ([`call_journal`](super::call_journal)), and its first checkpoint and `window` record are in the KV
//! (`call/{gateway}/c{n}/checkpoint` and `…/window`); only then is the envelope sent. An entry the disk will not take
//! refuses the dispatch by name (`call_mandate_not_durable`): nothing is sent.
//!
//! A gateway mints for every protected kind, whatever its own preflight said about `cancellable` (the provider's rule
//! decides, Q5). It mints nothing it cannot: without a TLS identity, for a call whose operation cannot be derived
//! (the provider will refuse it the same way), or with [`MAX_ISSUED_CALLS`] held — each counted.
//!
//! # The records (owner-signed, verified at read)
//!
//! Any admitted member can write any key, so neither record is trusted for where it sits:
//! - `checkpoint` is a `SignedRevocationCheckpoint`, used only when its authority and scope are its key's and it is
//!   signed by that gateway's node key (`take_kv_copy` at a provider; [`verified_checkpoint`] here);
//! - `window` is a [`CallWindow`] signed as `call/window` by the issuer's node key, in its fleet ([`window_payload`]), used
//!   only when its `gateway` and `term` are its key's and the signature is under a node key of that gateway
//!   ([`verified_window`]).
//!
//! A record that fails reads as **absent**. `window` has two readers. To the collector its absence moves the floor later,
//! never earlier: a forged record can only delay collection, never hasten it. To [`begin_revoke`], for a call this process does not
//! hold — after a restart of a gateway without its journal —, it says that the call was this gateway's, as the call's checkpoint does:
//! a member that writes over **both** then makes the cancel answer [`RevokeRefusal::UnknownTerm`], and the call runs to the end of
//! its window. With the journal a cancel reads neither.
//!
//! # The revoke and the re-assertion
//!
//! [`revoke_call`] puts the call's next checkpoint (sequence 2, its term revoked) on disk, in the journal, then in the KV, and offers it to this node's
//! own authority. A provider learns it from the KV (its feeder reads the key only for a window it holds) and its sweep
//! stops the work — bound 1. The cancel doors (A2A `tasks/cancel`, MCP `notifications/cancelled`,
//! `GossipAgent::cancel_call`) take the revoke in its two steps: [`begin_revoke`] signs the revoking checkpoint and
//! applies it to this node's own authority, the door **forwards it to the provider at once** (`call_cancel`, the row's
//! PR 3 — the primary path; the KV is the fallback), and [`finish_revoke`] writes it durably, the caller's
//! acknowledgement waiting for that alone (§9 O10, the maintainer's decision of 2026-11-20). The revocation is the
//! gateway's own signed act, true when it is signed; only the gateway's promise that it is *on disk* waits for the
//! disk.
//!
//! **A cancel is written twice** (#1225), over the checkpoint and at `…/revoked-{tag}`, a key nobody can guess beforehand ([`CallTag`]), where whatever stands refuses a call that has not begun; and
//! it is answered as made only once it was read back ([`write_cancel`]).
//!
//! **The gateway re-asserts its checkpoint** (#775's review, H1): it watches its own `call/{self}/` keys, and when one
//! holds anything but what it wrote — another member's value, a tombstone, its own first checkpoint written back over
//! the revoking one — it writes its newest again, at a later stamp. What it holds is in memory ([`Issued`], at most
//! [`MAX_ISSUED_CALLS`]); after a restart it holds again what its journal says ([`restore`]), and writes both KV records of each
//! such call again where they are missing or not its own ([`assert_restored`]), and forwards each cancel once more ([`forward_again`]).
//!
//! # The collector (D-5), owner-only
//!
//! Off unless `collect_expired_records` is on. **Each node deletes only records its own agent wrote** (the
//! maintainer's decision of 2026-11-15): a gateway its own `call/` pairs and its own grant issue records (`issued`,
//! `checkpoint`), a door the use markers and releases it signed — each checked against this node's key before it is
//! tombstoned, never earlier than D-5's floor. Another agent's record, and any record that does not verify, is left
//! alone; one at a path naming this node is counted. See [`collect`].

use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};
use std::sync::Arc;

use bytes::Bytes;
use serde::{Deserialize, Serialize};

use super::gateway_authority::{arguments_digest, call_checkpoint_key, call_revocation_key, holds_call_checkpoints, is_call_revocation, CallTag, grant_holder_from_segment, grant_holder_segment, mandate_operation, possession_request, PresentedCallMandate, CALL_KEY_PREFIX};
use super::gateway_caller::node_principal;
use super::TaskCtx;
use mycelium_core::sig;
use crate::knowledge::issuer::{Authenticity, IssuerPath, MemberKeySource, MemberKeys, TrustedExternalIssuers};
use crate::mandate::authority::{RevocationCheckpoint, SignedRevocationCheckpoint};
use crate::mandate::grant::{prove_possession, SignedMandateGrant, CALL_SCOPE_PREFIX, GRANT_TTL_CAP_SECS};
use crate::mandate::{Mandate, PrincipalId, TermId};
use crate::node_id::NodeId;

/// The most calls a gateway holds in memory as issued — for the re-assertion and the revoke — at once: the
/// provider's own cap on the windows it holds ([`MAX_CALL_WINDOWS`](super::gateway_authority::MAX_CALL_WINDOWS)).
/// At it, the gateway mints nothing (counted, `call_mints_refused`) until windows end.
pub const MAX_ISSUED_CALLS: usize = super::gateway_authority::MAX_CALL_WINDOWS;

/// How often the collector runs.
const COLLECT_INTERVAL_MS: u64 = 60_000;

/// How many records' terms (and grants) a collection reads, and how many terms the re-assertion re-signs, between
/// yields to the runtime. A pass verifies each record's signature and signs each tombstone it gossips — about a
/// millisecond a record in a debug build — and a minute's backlog is thousands of records: run without a yield, it
/// holds its worker for seconds, and the tasks that worker would have run next wait with it — a cancel-forward among
/// them (the CI soak's bound 1, 2.1–3.2 s). The re-assertion signs once per term it re-reads, up to `REASSERT_QUEUE`
/// keys a wake, or every held call when its queue overflowed.
const COLLECT_PER_YIELD: usize = 64;

/// How many written keys the re-assertion queues before it falls back to re-reading every call it holds.
pub(crate) const REASSERT_QUEUE: usize = 4_096;

/// **A `call:` mandate's window, as its issuer signs it** (`call/{gateway}/{term}/window`): what any node reads D-5's
/// floor from, since a checkpoint carries no window.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub(crate) struct CallWindow {
    /// The gateway that issued the mandate, `node:{id}`, as the key names it.
    pub(crate) gateway: String,
    pub(crate) term: String,
    pub(crate) valid_until_ms: u64,
}

/// A [`CallWindow`] and the issuer's signature over [`window_payload`], as a record carries it (`sig::Signature`).
#[derive(Clone, Debug, Serialize, Deserialize)]
pub(crate) struct SignedCallWindow {
    pub(crate) window: CallWindow,
    pub(crate) sig: String,
}

/// What a `window` record's signature covers: the gateway and the term, each a little-endian `u32` length and its bytes, and
/// `valid_until_ms` as eight little-endian bytes.
pub(crate) fn window_payload(w: &CallWindow) -> Vec<u8> {
    let mut out = Vec::new();
    super::gateway_caller::put_field(&mut out, w.gateway.as_bytes());
    super::gateway_caller::put_field(&mut out, w.term.as_bytes());
    out.extend_from_slice(&w.valid_until_ms.to_le_bytes());
    out
}

/// The key of a `call:` mandate's window record: `call/{gateway segment}/{term}/window`.
pub(crate) fn call_window_key(gateway: &str, term: &str) -> String {
    format!("{CALL_KEY_PREFIX}{}/{term}/window", grant_holder_segment(gateway))
}

/// What a `call/{segment}/{term}/{leaf}` key names: `(gateway principal, term)`. `None` for any other shape, or a
/// segment that names no node.
pub(crate) fn call_key_names(key: &str) -> Option<(String, String)> {
    let mut parts = key.strip_prefix(CALL_KEY_PREFIX)?.split('/');
    let (segment, term, _leaf) = (parts.next()?, parts.next()?, parts.next()?);
    if parts.next().is_some() || term.is_empty() {
        return None;
    }
    let gateway = grant_holder_from_segment(segment)?;
    gateway.starts_with("node:").then(|| (gateway, term.to_string()))
}

/// The member keys a record is verified against: this node's view of every member's keys, and its own current key
/// for itself — so a build without `compliance`, whose view is empty, still reads back what it wrote. **A key this node has replaced
/// is not among them**, also for its own records: whoever kept a copy of it could date one back.
pub(crate) fn record_keys(ctx: &TaskCtx) -> std::collections::HashMap<NodeId, MemberKeys> {
    let mut members = super::gateway_member_keys(ctx);
    if let Some(tls) = ctx.tls.get() {
        let own = members.entry(ctx.node_id.clone()).or_default();
        let key = tls.verifying_key_bytes();
        if !own.retained.contains(&key) {
            own.retained.push(key);
        }
    }
    members
}

/// Did a **member's** current key make it? The authority of these records is a node, never a configured issuer.
fn by_a_member(a: Authenticity) -> bool {
    matches!(a, Authenticity::Current { path: IssuerPath::Member(_), .. })
}

/// **A `window` record, verified at read**: its body's `gateway` and `term` are the key's and it is signed, in this fleet, by
/// a node key of that gateway. `None` for anything else — absent.
pub(crate) fn verified_window(ctx: &TaskCtx, key: &str, bytes: &[u8]) -> Option<CallWindow> {
    let (gateway, term) = call_key_names(key)?;
    let SignedCallWindow { window: w, sig } = serde_json::from_slice(bytes).ok()?;
    if w.gateway != gateway || w.term != term {
        return None;
    }
    let node = gateway.strip_prefix("node:")?.parse().ok()?;
    super::gateway_caller::signed_by_node(ctx, &sig::domain::CALL_WINDOW, &node, &window_payload(&w), &sig).then_some(w)
}

/// **A `checkpoint` record, verified at read**: its authority and scope are the key's and it is signed by that
/// gateway's node key. `None` for anything else.
pub(crate) fn verified_checkpoint(fleet: sig::FleetId, key: &str, bytes: &[u8], members: &impl MemberKeySource) -> Option<RevocationCheckpoint> {
    let (gateway, term) = call_key_names(key)?;
    let signed: SignedRevocationCheckpoint = serde_json::from_slice(bytes).ok()?;
    let c = &signed.checkpoint;
    if c.authority.as_str() != gateway || c.scope != format!("{CALL_SCOPE_PREFIX}{term}") {
        return None;
    }
    let verified = by_a_member(signed.authenticity(fleet, members, &TrustedExternalIssuers::new()));
    verified.then_some(signed.checkpoint)
}

/// One call this gateway issued, as it holds it: what its newest checkpoint is, so it can be signed again — the
/// signature is deterministic, so the same bytes — and the end of its window.
#[derive(Clone, Debug)]
pub(crate) struct Issued {
    seq: u64,
    at_ms: u64,
    revoked: bool,
    until_ms: u64,
    /// The highest sequence **this process** wrote durably (#794's review, K1): the re-assertion writes without an
    /// fsync, so a checkpoint in the KV is not, by itself, a checkpoint on disk.
    durable_seq: u64,
    /// The provider the call was sent to — where the cancel-forward goes (I4, PR 3). `None` for a term this process
    /// learned from the KV after a restart without the journal, so its cancel reaches the provider only by the KV.
    target: Option<NodeId>,
    /// What tells the call's revocation key. `None` for a call this process knows from the KV alone, which does not say it: its cancel is
    /// written over the checkpoint, and at the other key only where an earlier one of this gateway's stands there.
    tag: Option<CallTag>,
}

/// The gateway's state for the calls it mints, on `TaskCtx`. A papaya map, so it adds no lock.
#[derive(Default)]
pub(crate) struct CallIssuer {
    /// Each term this gateway minted and holds, until its window's end + 2·skew.
    issued: papaya::HashMap<String, Issued>,
    /// Calls whose window has ended and whose KV records are not deleted yet: when each ended. Not counted against
    /// [`MAX_ISSUED_CALLS`]; at most what was minted within `max_drain_secs` and two collections.
    ended: papaya::HashMap<String, u64>,
    /// The same calls on this node's disk, for the next process.
    pub(crate) journal: super::call_journal::CallJournal,
    /// The collector's and the re-assertion's tasks are started once.
    collector: AtomicBool,
    watcher: AtomicBool,
    pub(crate) mints: AtomicU64,
    pub(crate) mints_refused: AtomicU64,
    pub(crate) reasserted: AtomicU64,
    pub(crate) call_records_collected: AtomicU64,
    pub(crate) call_records_unverifiable: AtomicU64,
    pub(crate) grant_records_collected: AtomicU64,
    /// I4, PR 3: this gateway's cancel receipts, by class (`CancelClass::label`).
    pub(crate) cancel_receipts: papaya::HashMap<&'static str, u64>,
    /// I4, PR 3: cancel-forwards this node refused as a provider, by reason (`cancel_not_from_issuer`, …).
    pub(crate) cancel_forwards_refused: papaya::HashMap<&'static str, u64>,
    /// §9 O13: this gateway's cancel-forward attempts and how each forward ended (`GET /stats` `call_cancel_forwards`).
    pub(crate) cancel_forwards: super::call_cancel::ForwardStats,
    /// I4, PR 3: the `/mcp` door's id → term table for `notifications/cancelled`, and its counters.
    pub(crate) mcp_cancels: super::call_cancel::McpCancels,
    /// §9 O17: the context these calls are issued under, so a dispatch-side revoke — whose caller holds only a borrow
    /// of it — can run its durable write on a task of its own past the answer's bound
    /// ([`call_cancel::revoke_within_bound`](super::call_cancel::revoke_within_bound)). Set at the node's start
    /// ([`start_collector`]); a `Weak`, so it keeps nothing alive.
    pub(crate) owner: std::sync::OnceLock<std::sync::Weak<TaskCtx>>,
    /// #1054: the re-assertion's wakes queued (by its prefix watch) and taken (each re-asserted), so a test can wait
    /// for the mint's own wake to be handled before it revokes ([`test_hooks::reassertion_drained`]).
    #[cfg(test)]
    reassert_wakes: Arc<test_hooks::ReassertWakes>,
}

impl CallIssuer {
    /// Is this node's collector running?
    #[cfg_attr(not(all(test, feature = "compliance")), allow(dead_code))]
    pub(crate) fn collecting(&self) -> bool {
        self.collector.load(Ordering::Acquire)
    }

    /// Has this process revoked `term`?
    pub(crate) fn is_revoked(&self, term: &str) -> bool {
        self.issued.pin().get(term).is_some_and(|issued| issued.revoked)
    }

    /// The terms this gateway holds as issued (the re-assertion's fallback walk; tests).
    pub(crate) fn issued_terms(&self) -> Vec<String> {
        self.issued.pin().keys().cloned().collect()
    }

    /// How many calls this gateway still knows of, those that are over and whose records are not deleted yet with them.
    #[cfg(all(test, feature = "compliance"))] // its one caller, `call_mint_tests`, is
    pub(crate) fn known(&self) -> usize {
        self.issued.len() + self.ended.len()
    }
}

/// Does this gateway mint for a `kind` call? Only with `gateway_mint_call_mandates`, a TLS identity, and for protected
/// work (the provider's own predicate, so a hosted capability's kind is minted for too).
pub(crate) fn mints_for(ctx: &TaskCtx, kind: &str) -> bool {
    ctx.config.gateway_mint_call_mandates && ctx.tls.get().is_some() && super::provider_enforcement::protected_here(&ctx.config, kind)
}

/// What one mint produced: `cm` for the envelope, and the two records to write before it is sent.
pub(crate) struct Minted {
    pub(crate) cm: serde_json::Value,
    pub(crate) term: String,
    target: NodeId,
    tag: CallTag,
    checkpoint: Vec<u8>,
    window: Vec<u8>,
    at_ms: u64,
    until_ms: u64,
}

/// The signed checkpoint `seq` of `term`'s scope, as this gateway issues it.
fn sign_checkpoint(ctx: &TaskCtx, term: &str, seq: u64, at_ms: u64, revoked: bool) -> Option<SignedRevocationCheckpoint> {
    let tls = ctx.tls.get()?;
    let c = RevocationCheckpoint {
        authority: PrincipalId::new(node_principal(&ctx.node_id))?,
        scope: format!("{CALL_SCOPE_PREFIX}{term}"),
        seq,
        issued_at_ms: at_ms,
        revoked: if revoked { std::iter::once(TermId::new(term)?).collect() } else { Default::default() },
    };
    SignedRevocationCheckpoint::sign(c, &sig::SecretKey::ed25519(&tls.signing_key()), tls.fleet()).ok()
}

/// `window` signed as its record.
fn sign_window(ctx: &TaskCtx, window: CallWindow) -> Option<Vec<u8>> {
    let sig = super::gateway_caller::sign_as(ctx, &sig::domain::CALL_WINDOW, &window_payload(&window))?;
    serde_json::to_vec(&SignedCallWindow { sig, window }).ok()
}

/// Test hook: hold `term` as issued until `until_ms`, as a mint does, with no record written.
#[cfg(all(test, feature = "compliance"))]
pub(crate) fn test_hold_issued(ctx: &TaskCtx, term: &str, until_ms: u64) {
    ctx.call_issuer.issued.pin().insert(term.to_string(), Issued { seq: 1, at_ms: 0, revoked: false, until_ms, durable_seq: 1, target: None, tag: None });
}

/// Test hook: `term` forgotten, as a restart forgets every call this gateway held; what is in the KV stays.
#[cfg(all(test, feature = "compliance"))]
pub(crate) fn test_forget_issued(ctx: &TaskCtx, term: &str) {
    ctx.call_issuer.issued.pin().remove(term);
    ctx.call_issuer.ended.pin().remove(term);
}

/// Test hook: the checkpoint `seq` of `term` this gateway would sign, written nowhere.
#[cfg(all(test, feature = "compliance"))]
pub(crate) fn test_sign_checkpoint(ctx: &TaskCtx, term: &str, seq: u64, at_ms: u64, revoked: bool) -> SignedRevocationCheckpoint {
    sign_checkpoint(ctx, term, seq, at_ms, revoked).expect("an identity")
}

/// **Mint the `call:` mandate for envelope `n`** of a `kind` call to `target` — `None`, minting nothing, where it
/// cannot (see the module doc).
#[allow(clippy::too_many_arguments)] // one call's facts
pub(crate) fn mint(ctx: &TaskCtx, kind: &str, payload: &[u8], claim: Option<&str>, target: &NodeId, n: u64, now_ms: u64) -> Option<Minted> {
    let refused = || {
        ctx.call_issuer.mints_refused.fetch_add(1, Ordering::Relaxed);
        #[cfg(feature = "metrics")]
        metrics::counter!("mycelium_gateway_call_mints_refused_total").increment(1);
        None
    };
    let tls = ctx.tls.get()?;
    if ctx.call_issuer.issued.len() >= MAX_ISSUED_CALLS {
        return refused();
    }
    let Ok((operation, resource, arguments)) = super::provider_enforcement::derive_call(kind, payload, claim, &target.to_string()) else {
        return refused();
    };
    let gateway = PrincipalId::new(node_principal(&ctx.node_id))?;
    let term = format!("c{n}");
    let until_ms = now_ms.saturating_add(ctx.config.call_mandate_ttl_secs.min(GRANT_TTL_CAP_SECS) * 1_000);
    let m = Mandate {
        holder: gateway.clone(),
        established_by: gateway.clone(),
        purpose: format!("call {term} dispatched by {}", gateway.as_str()),
        scope: format!("{CALL_SCOPE_PREFIX}{term}"),
        operations: vec![mandate_operation(&operation, &resource)],
        epoch: 1,
        term: TermId::new(&term)?,
        valid_from_ms: now_ms,
        valid_until_ms: until_ms,
    };
    let first = sign_checkpoint(ctx, &term, 1, now_ms, false)?;
    let key = sig::SecretKey::ed25519(&tls.signing_key());
    let proof = prove_possession(&m, &possession_request(&operation, &resource, &arguments_digest(&arguments)), &key, tls.fleet()).ok()?;
    let grant = SignedMandateGrant::sign(m, &key, tls.fleet()).ok()?;
    let checkpoint = serde_json::to_vec(&first).ok()?;
    let window = CallWindow { gateway: gateway.as_str().to_string(), term: term.clone(), valid_until_ms: until_ms };
    let window = sign_window(ctx, window)?;
    let tag = CallTag::of(&grant);
    let cm = serde_json::to_value(PresentedCallMandate::new(grant, &proof, first)).ok()?;
    Some(Minted { cm, term, target: target.clone(), tag, checkpoint, window, at_ms: now_ms, until_ms })
}

/// A record on disk — the WAL's required-sync write, fsynced before it is applied or gossiped — or why not. A node
/// with no `[persistence]` writes in memory, as every owned record there is written. **`Ok` says that the store held it when it was read
/// back** (#1225): its callers go on from the record being there, a mint to find its call again, a cancel to be heard.
pub(super) async fn write_durable(ctx: &TaskCtx, key: String, value: Vec<u8>) -> Result<(), mycelium_core::receipt::ReceiptError> {
    let (at, bytes) = (key.clone(), Bytes::from(value.clone()));
    write_once(ctx, key, value).await?;
    if super::grant_revocations::stands(ctx, &at, &bytes) {
        return Ok(());
    }
    Err(mycelium_core::receipt::ReceiptError::DurabilityNotEstablished { persistence_configured: ctx.wal.get().is_some(), reason: format!("another member keeps writing over {at}") })
}

/// [`write_durable`]'s write, not read back.
async fn write_once(ctx: &TaskCtx, key: String, value: Vec<u8>) -> Result<(), mycelium_core::receipt::ReceiptError> {
    let op = mycelium_core::receipt::OperationId::generate(&ctx.node_id);
    let attempt = mycelium_core::receipt::AttemptId::fresh(&op);
    let key: Arc<str> = Arc::from(key.as_str());
    let written = if ctx.wal.get().is_some() {
        mycelium_core::ops::kv_set_requiring_sync(ctx, op, attempt, key, Bytes::from(value), None).await
    } else {
        mycelium_core::ops::kv_set_with_receipt(ctx, op, attempt, key, Bytes::from(value), None).await
    };
    written.map(|_| ())
}

/// How many records at the revocation keys of one call are verified, the newest first, to find an earlier cancel of this gateway's: whoever writes
/// more than that under the call hides it, and holds no worker for long.
const READ_AT_MOST: usize = 256;

/// The newest checkpoint of `term` in the KV that this gateway signed under its present key, and what tells the key it stands at. **For a call this process does
/// not hold**, whose tag it therefore does not know: the call's checkpoint, and the [`READ_AT_MOST`] newest records at its revocation keys.
fn newest_checkpoint(ctx: &TaskCtx, term: &str) -> Option<(RevocationCheckpoint, Option<CallTag>)> {
    let over_first = call_checkpoint_key(&node_principal(&ctx.node_id), term);
    let of_call = format!("{}revoked-", over_first.strip_suffix("checkpoint")?);
    let mut own: Vec<(u64, CallTag, Arc<str>)> = crate::store::scan_kv_prefix(&ctx.kv_state, &of_call)
        .into_iter()
        .filter_map(|(key, _)| Some((super::grant_revocations::entry(ctx, &key)?.0, CallTag::from_hex(key.strip_prefix(of_call.as_str())?)?, key)))
        .collect();
    own.sort_unstable_by_key(|(stamp, ..)| std::cmp::Reverse(*stamp));
    if own.len() > READ_AT_MOST {
        tracing::warn!(term, records = own.len(), read = READ_AT_MOST, "more records stand at a call's revocation keys than are read: a cancel of this gateway's among the others is not seen");
    }
    let at_own = own.into_iter().take(READ_AT_MOST).filter_map(|(_, tag, key)| Some((signed_at(ctx, &key)?, Some(tag))));
    signed_at(ctx, &over_first).map(|c| (c, None)).into_iter().chain(at_own).max_by_key(|(c, tag)| (c.seq, tag.is_some()))
}

/// The checkpoint at `key`, one of a call's, if this gateway signed it under its present key.
fn signed_at(ctx: &TaskCtx, key: &str) -> Option<RevocationCheckpoint> {
    verified_checkpoint(super::fleet_of(ctx)?, key, &mycelium_core::ops::kv_get(ctx, key)?, &record_keys(ctx))
}

/// The key of the revocation of `term`, where this process holds the call and what tells the key.
pub(crate) fn revocation_key(ctx: &TaskCtx, term: &str) -> Option<String> {
    let tag = ctx.call_issuer.issued.pin().get(term)?.tag?;
    Some(call_revocation_key(&node_principal(&ctx.node_id), term, &tag))
}

/// **Write a cancel at both its keys and read it back.** `true`: the signed one stands at one of them, and something at the revocation
/// key, where this process knows that: then no provider they reach begins the call. Where the store has no room for a value at the revocation key, a deletion is written there,
/// which a store always takes and which refuses a new call as well.
fn write_cancel(ctx: &TaskCtx, term: &str, signed: &Bytes) -> bool {
    let over_first = super::grant_revocations::stands(ctx, &call_checkpoint_key(&node_principal(&ctx.node_id), term), signed);
    let Some(own) = revocation_key(ctx, term) else { return over_first };
    let at_own = super::grant_revocations::stands(ctx, &own, signed);
    bar_without_room(ctx, &own);
    (over_first || at_own) && super::grant_revocations::entry(ctx, &own).is_some()
}

/// A deletion at the revocation key, where nothing stands.
fn bar_without_room(ctx: &TaskCtx, key: &str) {
    if super::grant_revocations::entry(ctx, key).is_none() {
        let _ = mycelium_core::ops::kv_delete(ctx, Arc::from(key));
    }
}

/// Write one of this gateway's own records where the journal already holds what it says: applied and gossiped, without a sync.
fn write_again(ctx: &TaskCtx, key: String, value: Vec<u8>) -> Result<(), mycelium_core::receipt::ReceiptError> {
    let key: Arc<str> = Arc::from(key);
    match mycelium_core::ops::kv_set_reporting(ctx, Arc::clone(&key), Bytes::from(value)).1 {
        Some(mycelium_core::receipt::LocalApplication::Refused) => {
            Err(mycelium_core::receipt::ReceiptError::StoreFull { key, cap: ctx.kv_state.max_store_entries })
        }
        _ => Ok(()),
    }
}

/// **Put a mint on disk and hold the call as issued** — before its envelope is sent. `Err`: it is not on disk, and the call must
/// not be sent.
///
/// On disk it is one entry of the gateway's own journal ([`call_journal`](super::call_journal)), with the provider and the digest of
/// what the door calls it; the two KV records follow unsynced, since a restart makes them again from that. A gateway without
/// the journal writes the two records synced instead, as `[persistence]` lets it.
/// `Err(StoreFull)`: the store refused a record at its live-entry cap (ER43's review, M3) — answered `store_full`.
pub(crate) async fn record(ctx: &TaskCtx, minted: Minted) -> Result<(), mycelium_core::receipt::ReceiptError> {
    let gateway = node_principal(&ctx.node_id);
    #[cfg(test)]
    let started = mycelium_core::sim_seam::mono_instant();
    let (cp_key, window_key) = (call_checkpoint_key(&gateway, &minted.term), call_window_key(&gateway, &minted.term));
    let journal = &ctx.call_issuer.journal;
    if journal.is_open() {
        let handle = super::call_cancel::door_handle();
        journal.issued(&minted.term, &minted.target, minted.tag, minted.at_ms, minted.until_ms, handle.as_ref()).await.map_err(|e| {
            mycelium_core::receipt::ReceiptError::DurabilityNotEstablished { persistence_configured: true, reason: e.to_string() }
        })?;
        write_again(ctx, cp_key, minted.checkpoint)?;
        write_again(ctx, window_key, minted.window)?;
    } else {
        write_durable(ctx, cp_key, minted.checkpoint).await?;
        write_durable(ctx, window_key, minted.window).await?;
    }
    #[cfg(test)]
    test_hooks::note_record_latency(&ctx.node_id, started.elapsed());
    ctx.call_issuer.issued.pin().insert(
        minted.term,
        Issued { seq: 1, at_ms: minted.at_ms, revoked: false, until_ms: minted.until_ms, durable_seq: 1, target: Some(minted.target), tag: Some(minted.tag) },
    );
    ctx.call_issuer.mints.fetch_add(1, Ordering::Relaxed);
    #[cfg(feature = "metrics")]
    metrics::counter!("mycelium_gateway_call_mints_total").increment(1);
    Ok(())
}

/// Why a revoke did not stand.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) enum RevokeRefusal {
    /// This node has no TLS identity to sign with.
    NoIdentity,
    /// This gateway holds no call of that term in memory, and found no record of its own of one in the KV.
    UnknownTerm,
    /// The revoking checkpoint is not on disk. It is signed and stands in this process — offered to its own
    /// authority, and forwarded to the provider where a cancel door sent it (§9 O10) — but no restart keeps it.
    NotDurable(String),
    /// It is made, on disk where this node has one, and the KV does not hold it as this gateway wrote it (#1225): another member keeps writing
    /// over it, or the store has no room. The gateway writes it again while the call's window stands. `forwarded`: whether this process knows the
    /// provider, and so has sent it there.
    NotStanding { forwarded: bool },
}

/// **Cancel the call of `term`** (I4): its next checkpoint, its term revoked, offered to this node's own authority
/// (and its sweep run, so work admitted here stops now) and written durably where a provider reads it. `Ok(true)`:
/// this call wrote the revoking checkpoint to disk; `Ok(false)`: this process had already written it durably. A revoke
/// whose write the disk refused is answered `NotDurable` and stands in this process only; called again it writes the
/// same checkpoint (its signature is deterministic) and answers `Ok(true)` once the disk takes it — whatever the KV
/// holds meanwhile, since the re-assertion writes without an fsync (#794's review, K1).
///
/// The term is known from memory, which a restart fills from the gateway's journal, or — without the journal — from this gateway's
/// own verified `window` record and checkpoint in the KV. Two revokes of one term at once make one checkpoint: the
/// transition to revoked is one papaya `compute` (retry-safe: it reads only its input), and the loser writes the
/// winner's.
#[cfg_attr(not(all(test, feature = "compliance")), allow(dead_code))] // the tests' entry; the doors go through `begin_revoke`
pub(crate) async fn revoke_call(ctx: &TaskCtx, term: &str) -> Result<bool, RevokeRefusal> {
    revoke(ctx, term).await
}

/// [`revoke_call`]: both steps, with nothing between them — for a call that was never sent, which has nothing to
/// forward (`call_cancel::cancelled_before_sent`).
pub(crate) async fn revoke(ctx: &TaskCtx, term: &str) -> Result<bool, RevokeRefusal> {
    let pending = begin_revoke(ctx, term)?;
    finish_revoke(ctx, &pending).await
}

/// **A revocation signed and applied here, not yet on disk** (§9 O10): what [`begin_revoke`] did, what a cancel door
/// forwards, and what [`finish_revoke`] writes.
pub(crate) struct PendingRevoke {
    term: String,
    /// The signed revoking checkpoint — what the cancel-forward carries.
    pub(crate) checkpoint: SignedRevocationCheckpoint,
    /// The provider the call was sent to, if this process knows it.
    pub(crate) target: Option<NodeId>,
    /// When this gateway reads the call's window as ended (`hlc.decision_now_ms()`): its `valid_until_ms` and twice the
    /// skew, the same past-its-window test as [`reassert`]'s. The cancel-forward is not re-sent past it.
    pub(crate) window_end_ms: u64,
    until_ms: u64,
    /// Its sequence, and whether this process has written it durably already (then [`finish_revoke`] writes nothing).
    seq: u64,
    on_disk: bool,
    /// The term was revoked already, by an earlier cancel (in this process, or read back from the KV after a restart),
    /// so this cancel's forward is a repeat (#956): the earlier one may have stopped the work, and a provider that has
    /// since evicted that stop's record answers a repeat as if the call had finished on its own.
    pub(crate) repeat: bool,
}

/// **The revoke's first step** — no await in it: the call's next checkpoint, its term revoked, held as issued, signed,
/// and offered to this node's own authority (its sweep run, so work admitted here stops now). Nothing is written to the
/// KV or the disk: that is [`finish_revoke`]. A door may forward [`PendingRevoke::checkpoint`] in between — the
/// gateway's revocation is its own signed act, true once signed (the maintainer's decision of 2026-11-20, §9 O10).
pub(crate) fn begin_revoke(ctx: &TaskCtx, term: &str) -> Result<PendingRevoke, RevokeRefusal> {
    if super::fleet_of(ctx).is_none() {
        return Err(RevokeRefusal::NoIdentity);
    }
    let held = ctx.call_issuer.issued.pin().get(term).cloned();
    let issued = match held {
        Some(i) => i,
        None => {
            let window_key = call_window_key(&node_principal(&ctx.node_id), term);
            let window = mycelium_core::ops::kv_get(ctx, &window_key).and_then(|b| verified_window(ctx, &window_key, &b));
            let held = newest_checkpoint(ctx, term);
            // Either record is this gateway's word that the call is its own. Without the window, the end is the latest a call
            // of that checkpoint can have, as the collector reads it.
            let until_ms = match (&window, &held) {
                (Some(w), _) => w.valid_until_ms,
                (None, Some((c, _))) => c.issued_at_ms.saturating_add(GRANT_TTL_CAP_SECS * 1_000),
                (None, None) => return Err(RevokeRefusal::UnknownTerm),
            };
            let issued = Issued {
                seq: held.as_ref().map_or(1, |(c, _)| c.seq),
                at_ms: held.as_ref().map_or(0, |(c, _)| c.issued_at_ms),
                revoked: held.as_ref().is_some_and(|(c, _)| c.revoked.iter().any(|t| t.as_str() == term)),
                until_ms,
                // What the KV holds after a restart may have come back by gossip from a copy this gateway never
                // fsynced: nothing is taken as on disk until this process writes it.
                durable_seq: 0,
                // The KV does not say it: this cancel reaches the provider by the KV only.
                target: None,
                tag: held.as_ref().and_then(|(_, tag)| *tag),
            };
            // Held from here, so what this process writes durably is remembered (and re-asserted).
            let _ = ctx.call_issuer.issued.pin().try_insert(term.to_string(), issued.clone());
            issued
        }
    };
    let now = ctx.hlc.moment().wall_ms;
    // Only a checkpoint signed under this node's present key can stand at the last number, and there is none after it.
    let Some(seq) = issued.seq.checked_add(1) else { return Err(RevokeRefusal::NotDurable("the call's checkpoint has the last sequence number there is".into())) };
    let next = Issued { seq, at_ms: now, revoked: true, until_ms: issued.until_ms, durable_seq: issued.durable_seq, target: issued.target.clone(), tag: issued.tag };
    // Held as issued **before** the write: the re-assertion compares the KV with what it holds, so it must never
    // hold the first checkpoint while the revoking one is in the KV — it would write the first back over it.
    let won = !issued.revoked
        && matches!(
            ctx.call_issuer.issued.pin().compute(term.to_string(), |entry| match entry {
                Some((_, cur)) if cur.revoked => papaya::Operation::Abort(()),
                _ => papaya::Operation::Insert(next.clone()),
            }),
            papaya::Compute::Inserted(..) | papaya::Compute::Updated { .. }
        );
    let revoking = if won { next } else { ctx.call_issuer.issued.pin().get(term).cloned().filter(|i| i.revoked).unwrap_or(issued) };
    let Some(signed) = sign_checkpoint(ctx, term, revoking.seq, revoking.at_ms, true) else { return Err(RevokeRefusal::NoIdentity) };
    if won && let Some(authority) = ctx.execution_authority.get() {
        let _ = authority.offer_checkpoint(&signed, now, super::fleet_of(ctx), &super::gateway_member_keys(ctx));
        authority.sweep(now);
    }
    // Already on disk — written durably by this process at or past this sequence: nothing to write. Only this
    // process's own record of its durable writes decides it (#794's review, K1): the KV may hold the revoking
    // checkpoint because the re-assertion wrote it without an fsync.
    let on_disk = revoking.durable_seq >= revoking.seq;
    let window_end_ms = revoking.until_ms.saturating_add(2 * skew_ms(ctx));
    Ok(PendingRevoke { term: term.to_string(), checkpoint: signed, target: revoking.target, window_end_ms, until_ms: revoking.until_ms, seq: revoking.seq, on_disk, repeat: !won })
}

/// **The revoke's second step: the revoking checkpoint on disk** — an entry of the gateway's journal, synced, and then the KV
/// records, applied and gossiped only once that sync returns; without the journal, the WAL's required-sync write of the one over the first
/// checkpoint. `Ok(true)`: written now; `Ok(false)`: this process had written it durably already. Both only with the cancel read back from
/// the KV (`Err(NotStanding)` otherwise), however often it is asked. `Err(NotDurable)`: not on disk — it stands in memory, here and wherever it was forwarded.
pub(crate) async fn finish_revoke(ctx: &TaskCtx, pending: &PendingRevoke) -> Result<bool, RevokeRefusal> {
    let bytes = Bytes::from(serde_json::to_vec(&pending.checkpoint).map_err(|e| RevokeRefusal::NotDurable(e.to_string()))?);
    let stands = |written| if write_cancel(ctx, &pending.term, &bytes) { Ok(written) } else { Err(RevokeRefusal::NotStanding { forwarded: pending.target.is_some() }) };
    if pending.on_disk {
        return stands(false);
    }
    #[cfg(test)]
    test_hooks::before_revoke_write(&ctx.node_id).await;
    #[cfg(test)]
    if test_hooks::refuse_revoke_write(&ctx.node_id) {
        return Err(RevokeRefusal::NotDurable("refused by a test hook".into()));
    }
    let journal = &ctx.call_issuer.journal;
    if journal.is_open() {
        let at_ms = pending.checkpoint.checkpoint.issued_at_ms;
        journal.revoked(&pending.term, pending.seq, at_ms, pending.until_ms).await.map_err(|e| RevokeRefusal::NotDurable(e.to_string()))?;
    } else {
        // Over the first checkpoint, which the store takes at its cap too; the other key follows, and after a restart one of them is enough.
        let cp_key = call_checkpoint_key(&node_principal(&ctx.node_id), &pending.term);
        match write_once(ctx, cp_key, bytes.to_vec()).await {
            Ok(()) => {}
            // No room, which is no fault of a disk: both keys are tried below, and one of them takes a deletion. A node that has a disk does not say
            // that the cancel is on it.
            Err(mycelium_core::receipt::ReceiptError::StoreFull { .. }) if ctx.wal.get().is_none() => {}
            Err(e) => {
                if matches!(e, mycelium_core::receipt::ReceiptError::StoreFull { .. }) {
                    let _ = write_cancel(ctx, &pending.term, &bytes);
                }
                return Err(RevokeRefusal::NotDurable(e.to_string()));
            }
        }
    }
    let written = pending.seq;
    ctx.call_issuer.issued.pin().update(pending.term.clone(), move |i| Issued { durable_seq: i.durable_seq.max(written), ..i.clone() });
    #[cfg(feature = "metrics")]
    metrics::counter!("mycelium_gateway_calls_cancelled_total").increment(1);
    stands(true)
}

/// What [`look_at`] found of a call's checkpoint records.
#[derive(Clone, Copy, PartialEq, Eq)]
enum Found {
    /// As this gateway wrote them, or not its to write any more.
    Right,
    Written,
    /// Not right, and the store took nothing.
    NoRoom,
}

/// **Write this gateway's newest checkpoint for `term` again if the KV holds anything else** (#775's H1, #1225): another
/// member's value, a tombstone, or an older checkpoint of this gateway's written back over a newer one; a cancel at both its keys.
/// Nothing for a term it does not hold, or one past its floor (the collector's). `true`: re-asserted.
pub(crate) fn reassert(ctx: &TaskCtx, term: &str) -> bool {
    look_at(ctx, term) == Found::Written
}

fn look_at(ctx: &TaskCtx, term: &str) -> Found {
    let Some(issued) = ctx.call_issuer.issued.pin().get(term).cloned() else { return Found::Right };
    if ctx.hlc.decision_now_ms() > issued.until_ms.saturating_add(2 * skew_ms(ctx)) {
        return Found::Right;
    }
    let Some(fleet) = super::fleet_of(ctx) else { return Found::Right };
    let Some(ours) = sign_checkpoint(ctx, term, issued.seq, issued.at_ms, issued.revoked).and_then(|s| serde_json::to_vec(&s).ok()).map(Bytes::from) else { return Found::Right };
    let over_first = call_checkpoint_key(&node_principal(&ctx.node_id), term);
    // A call that is not cancelled has nothing at its revocation key that this gateway wrote.
    let own = issued.tag.filter(|_| issued.revoked).map(|tag| call_revocation_key(&node_principal(&ctx.node_id), term, &tag));
    // A checkpoint of this gateway's own at or past the sequence it holds is never written over.
    let right_at = |key: &String| {
        let held = mycelium_core::ops::kv_get(ctx, key);
        held.as_ref() == Some(&ours) || held.and_then(|b| verified_checkpoint(fleet, key, &b, &record_keys(ctx))).is_some_and(|c| c.seq >= issued.seq)
    };
    let (own_right, first_right) = (own.as_ref().is_none_or(right_at), right_at(&over_first));
    if own_right && first_right {
        return Found::Right;
    }
    tracing::warn!(key = %over_first, "the call: checkpoint in the KV is not the one this gateway signs now: written over, or signed before its key was replaced; writing it again");
    let mut written = super::grant_revocations::put_right(ctx, &[over_first], [first_right], &ours);
    if let Some(own) = own {
        let own = [own];
        written += super::grant_revocations::put_right(ctx, &own, [own_right], &ours);
        bar_without_room(ctx, &own[0]);
    }
    // ER43's review, M2: counted, and answered as written, only when the store took it.
    if written == 0 {
        return Found::NoRoom;
    }
    ctx.call_issuer.reasserted.fetch_add(written, Ordering::Relaxed);
    #[cfg(feature = "metrics")]
    metrics::counter!("mycelium_gateway_call_checkpoints_reasserted_total").increment(written);
    Found::Written
}

/// **Hold again the calls an earlier process issued** whose window has not ended, from the gateway's own journal, and when the others
/// ended whose records are still to be deleted. Run once at start,
/// before any door serves; [`assert_restored`] follows once this node can sign.
pub(crate) fn restore(ctx: &TaskCtx, path: &std::path::Path) {
    let (now, skew2) = (ctx.hlc.moment(), 2 * skew_ms(ctx));
    let calls = ctx.call_issuer.journal.open(path, now, kept_past_the_window_ms(ctx));
    let (issued, ended) = (ctx.call_issuer.issued.pin(), ctx.call_issuer.ended.pin());
    for c in calls {
        if now.back(1).may_forget(c.until_ms.saturating_add(skew2)) {
            ended.insert(c.term, c.until_ms);
            continue;
        }
        ctx.call_issuer.journal.restored.fetch_add(1, Ordering::Relaxed);
        let (seq, at_ms) = c.revoked.unwrap_or((1, c.at_ms));
        issued.insert(c.term, Issued { seq, at_ms, revoked: c.revoked.is_some(), until_ms: c.until_ms, durable_seq: seq, target: Some(c.target), tag: Some(c.tag) });
    }
}

/// **The KV records of the calls [`restore`] took over, written again** where they are missing — they are not synced, so a crash can
/// lose them — or written over since; and the journal trimmed. On a task of its own: the calls can be cancelled without it.
pub(crate) fn assert_restored(ctx: &Arc<TaskCtx>) {
    if ctx.call_issuer.journal.restored.load(Ordering::Relaxed) == 0 {
        return;
    }
    let (ctx2, asking) = (Arc::clone(ctx), Arc::new(tokio::sync::Semaphore::new(FORWARDED_AGAIN_AT_ONCE)));
    ctx.spawn_task(async move {
        for (n, term) in ctx2.call_issuer.issued_terms().into_iter().enumerate() {
            if n > 0 && n.is_multiple_of(COLLECT_PER_YIELD) {
                tokio::task::yield_now().await;
            }
            take_newer(&ctx2, &term).await;
            assert_again(&ctx2, &term);
            forward_again(&ctx2, &term, &asking).await;
        }
        trim(&ctx2).await;
    });
}

/// How many cancels of an earlier process wait for their provider's first answer at once, 6 s each at most.
const FORWARDED_AGAIN_AT_ONCE: usize = 64;

/// **A cancel that an earlier process made, forwarded again** (#1225): the journal does not say whether the provider heard of it, so it is
/// told once more after each restart while the call's window stands. It answers what it did, and a call that has ended is not touched.
async fn forward_again(ctx: &Arc<TaskCtx>, term: &str, asking: &Arc<tokio::sync::Semaphore>) {
    if !ctx.call_issuer.is_revoked(term) {
        return;
    }
    let Ok(PendingRevoke { checkpoint, target: Some(target), window_end_ms, .. }) = begin_revoke(ctx, term) else { return };
    let Ok(place) = Arc::clone(asking).acquire_owned().await else { return };
    let (ctx2, term) = (Arc::clone(ctx), term.to_string());
    ctx.spawn_task(async move {
        let settle = |class: super::call_cancel::CancelClass| {
            tracing::info!(term, class = class.label(), "a cancel made before the restart was forwarded again");
            drop(place);
        };
        super::call_cancel::forward_once(&ctx2, &term, target, &checkpoint, window_end_ms, true, settle).await;
    });
}

/// **A cancel that the journal does not know and the KV does**: one made while the file could not be read. The checkpoint there, at either key, counts under this gateway's
/// present key alone, and only if its sequence is higher; else the gateway would go on from the first, and write it over the cancel when
/// a member touches the key.
async fn take_newer(ctx: &TaskCtx, term: &str) {
    // The call is held, and with it both its keys: two reads, however many records stand under `call/`.
    let at = [Some(call_checkpoint_key(&node_principal(&ctx.node_id), term)), revocation_key(ctx, term)];
    let Some(c) = at.iter().flatten().filter_map(|key| signed_at(ctx, key)).max_by_key(|c| c.seq) else { return };
    let revoked = c.revoked.iter().any(|t| t.as_str() == term);
    let until_ms = {
        let issued = ctx.call_issuer.issued.pin();
        let taken = issued.compute(term.to_string(), |entry| match entry {
            Some((_, i)) if i.seq < c.seq => papaya::Operation::Insert(Issued { seq: c.seq, at_ms: c.issued_at_ms, revoked, ..i.clone() }),
            _ => papaya::Operation::Abort(()),
        });
        let papaya::Compute::Updated { new: (_, now), .. } = taken else { return };
        now.until_ms
    };
    if revoked && ctx.call_issuer.journal.revoked(term, c.seq, c.issued_at_ms, until_ms).await.is_ok() {
        let seq = c.seq;
        ctx.call_issuer.issued.pin().update(term.to_string(), move |i| Issued { durable_seq: i.durable_seq.max(seq), ..i.clone() });
    }
}

/// How long after its window's end this gateway knows of a call: until its KV records are deleted (D-5's floor).
fn kept_past_the_window_ms(ctx: &TaskCtx) -> u64 {
    2 * skew_ms(ctx) + ctx.config.max_drain_secs * 1_000
}

/// Rewrite the journal of the calls held, if it holds twice what they need.
async fn trim(ctx: &TaskCtx) {
    let held = ctx.call_issuer.issued.len() + ctx.call_issuer.ended.len();
    ctx.call_issuer.journal.trim(held, ctx.hlc.moment(), kept_past_the_window_ms(ctx)).await;
}

/// Is `bytes`, at one of the keys of a call **that this gateway's memory says is over**, a record it signed, under whatever key it had
/// then? Whoever kept a replaced key wins nothing by it: when the record goes is not the record's to say.
fn was_own_call_record(ctx: &TaskCtx, key: &str, bytes: &[u8]) -> bool {
    let Some((gateway, term)) = call_key_names(key) else { return false };
    let once = |domain, payload: &[u8], sig: &str| super::gateway_caller::signed_by_node_once(ctx, domain, &ctx.node_id, payload, sig, 0);
    if key.ends_with("/window") {
        return serde_json::from_slice::<SignedCallWindow>(bytes)
            .is_ok_and(|s| s.window.gateway == gateway && s.window.term == term && once(&sig::domain::CALL_WINDOW, &window_payload(&s.window), &s.sig));
    }
    holds_call_checkpoints(key)
        && serde_json::from_slice::<SignedRevocationCheckpoint>(bytes).is_ok_and(|s| {
            let c = &s.checkpoint;
            c.authority.as_str() == gateway && c.scope == format!("{CALL_SCOPE_PREFIX}{term}") && once(&sig::domain::MANDATE_CHECKPOINT, &c.canonical_bytes(), &s.signature.to_base64())
        })
}

/// **The records of a call this gateway holds, as it signs them now**: its checkpoint and its cancel ([`reassert`]), and the window where the KV holds
/// no window of this call under a key that counts today. After a rotation neither does.
fn assert_again(ctx: &Arc<TaskCtx>, term: &str) {
    reassert(ctx, term);
    let Some(until_ms) = ctx.call_issuer.issued.pin().get(term).map(|i| i.until_ms) else { return };
    let gateway = node_principal(&ctx.node_id);
    let key = call_window_key(&gateway, term);
    if mycelium_core::ops::kv_get(ctx, &key).and_then(|b| verified_window(ctx, &key, &b)).is_some() {
        return;
    }
    if let Some(window) = sign_window(ctx, CallWindow { gateway, term: term.to_string(), valid_until_ms: until_ms }) {
        let _ = mycelium_core::ops::kv_set_over(ctx, Arc::from(key), Bytes::from(window));
    }
}

/// The skew D-5's floor counts twice: this node's execution authority's, else `[authority]`'s, else its default.
fn skew_ms(ctx: &TaskCtx) -> u64 {
    if let Some(a) = ctx.execution_authority.get() {
        return a.skew_ms();
    }
    ctx.config.authority.as_ref().map_or(super::DEFAULT_SKEW_MS, |a| a.skew_ms)
}

/// The records of a KV key family, grouped: each group's keys and their values.
/// Records grouped by `K`: each key with the bytes and the stamp the pass read it at.
type Grouped<K> = std::collections::BTreeMap<K, Vec<(Arc<str>, Bytes, u64)>>;

/// What one collection removed.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub(crate) struct Collected {
    pub(crate) call_records: usize,
    pub(crate) grant_records: usize,
}

/// **Collect what D-5 lets go at `now_ms` — only records this node's own agent wrote** (the maintainer's decision of
/// 2026-11-15: each agent's retention is a promise about its own records). This node deletes, with a tombstone:
/// - **as a gateway**, its own `call/{self}/{term}/…` records — the pair once its window record (or, with none, its
///   checkpoint) verifies under this node's key — past the window's end + 2·skew + `max_drain_secs`; and its own grant
///   issue records, `grant/…/issued` and `grant/…/checkpoint` signed under its key, past the later of the grant's
///   window + 2·skew and its issue + `grant_retention_secs`;
/// - **as a door**, the use markers and releases it signed (critique plan CR2), past their `at_ms` +
///   `grant_retention_secs` + 2·skew — never before the grant's window ends, since the retention is at least the
///   longest window.
///
/// **No other record is deleted.** Another agent's record — a member's `call/` pair, another issuer's grant, another
/// door's marker, an agent's request, an unsigned `revoked` or `refused` — is left alone; a record at a path that
/// names this node and does not verify under its key is left alone and counted (`call_records_unverifiable`). A
/// request record is unsigned, so it is never collected: after its grant's records go, the holder's status route
/// still answers it `expired` from it.
///
/// **Nor is a grant's `issued` or `checkpoint` signed under a key this node has replaced since**: a record counts here under today's key,
/// because whoever kept the old one could write an expired grant over a live one, and the genuine revocation beside it would be
/// deleted. So what this node issued within `grant_retention_secs` before a rotation stays, one set for each rotation, for
/// ever; only the store's cap (`max_store_entries`) bounds it. The same holds for the records of a call that no process holds any more.
///
/// **It yields to the runtime every [`COLLECT_PER_YIELD`] terms (and grants)**, so a pass over a minute's backlog does
/// not hold its worker, and the tasks waiting on it — a cancel-forward among them — run while it goes on. It decides
/// from the records as it read them when it began, and **each delete is held to the stamp it read**
/// ([`kv_delete_held`](mycelium_core::ops::kv_delete_held)): a value written at the key since — another member's,
/// while the pass yielded or on another worker — is newer, is left alone, and is not counted.
///
/// **After a leap of the clock** a call's records go as the call ends, if it came after the leap ([`Moment::may_forget`](crate::mandate::Moment::may_forget)):
/// how many calls a gateway holds is capped. A grant's wait until the leap is believed, for a grant may last longer than that.
pub(crate) async fn collect(ctx: &Arc<TaskCtx>, now: impl Into<crate::mandate::Moment>) -> Collected {
    let now = now.into();
    let now_ms = now.forget_ms;
    // Past `until_ms`, for a call.
    let over = |until_ms: u64| now.back(1).may_forget(until_ms);
    let members = record_keys(ctx);
    // `None` on a node with no identity: nothing at these keys was signed by it.
    let fleet = super::fleet_of(ctx);
    let me = node_principal(&ctx.node_id);
    let skew2 = 2 * skew_ms(ctx);
    let drain_ms = ctx.config.max_drain_secs * 1_000;
    let retention_ms = ctx.config.grant_retention_secs.max(GRANT_TTL_CAP_SECS) * 1_000;
    let mut out = Collected::default();
    let unverifiable = || {
        ctx.call_issuer.call_records_unverifiable.fetch_add(1, Ordering::Relaxed);
    };
    // Held to the stamp the pass read (#859's review): a value written at the key since — another member's, while the
    // pass yielded or on another worker — is newer and wins, and is neither deleted nor counted.
    let delete = |key: &Arc<str>, stamp: u64| mycelium_core::ops::kv_delete_held(ctx, Arc::clone(key), stamp);
    // Each record's bytes and stamp, read together from one entry.
    let read = |prefix: &str| -> Vec<(Arc<str>, Bytes, u64)> {
        let keys = crate::store::scan_kv_prefix(&ctx.kv_state, prefix);
        let store = ctx.kv_state.store.pin();
        keys.into_iter().filter_map(|(k, _)| store.get(k.as_ref()).and_then(|e| e.data.clone().map(|d| (k, d, e.timestamp)))).collect()
    };

    // `call/{self}/…`: this gateway's own pairs only.
    let own = format!("{CALL_KEY_PREFIX}{}/", grant_holder_segment(&me));
    let mut calls: Grouped<String> = Default::default();
    for (key, bytes, stamp) in read(&own) {
        if let Some((_, term)) = call_key_names(&key) {
            calls.entry(term).or_default().push((key, bytes, stamp));
        }
    }
    for (n, (term, records)) in calls.into_iter().enumerate() {
        if n > 0 && n.is_multiple_of(COLLECT_PER_YIELD) {
            tokio::task::yield_now().await;
        }
        // What this process holds says when the call ends, whatever a record says; and while it lasts, its records are kept as they
        // should be.
        let held = ctx.call_issuer.issued.pin().get(&term).map(|i| i.until_ms).or_else(|| ctx.call_issuer.ended.pin().get(&term).copied());
        if held.is_some_and(|until_ms| !over(until_ms.saturating_add(skew2))) {
            assert_again(ctx, &term);
            continue;
        }
        let leaf = |name: &str| records.iter().find(|(k, _, _)| k.ends_with(&format!("/{name}")));
        let floor_of = |until_ms: u64| until_ms.saturating_add(skew2).saturating_add(drain_ms);
        let floor = match held.or_else(|| leaf("window").and_then(|(k, b, _)| verified_window(ctx, k, b)).map(|w| w.valid_until_ms)) {
            Some(until_ms) => Some(floor_of(until_ms)),
            None => leaf("checkpoint").into_iter().chain(records.iter().filter(|(k, _, _)| is_call_revocation(k)))
                .find_map(|(k, b, _)| verified_checkpoint(fleet?, k, b, &members))
                .map(|c| floor_of(c.issued_at_ms.saturating_add(GRANT_TTL_CAP_SECS * 1_000))),
        };
        let Some(floor) = floor else {
            unverifiable();
            continue;
        };
        if !over(floor) {
            continue;
        }
        // Forgotten before the delete, so the re-assertion does not write back what is being collected.
        ctx.call_issuer.issued.pin().remove(&term);
        // Only the records this gateway writes, and each only if it is this gateway's: a value another member
        // wrote at one of the keys is left alone — read so by the pass, or written there since.
        for (key, bytes, stamp) in &records {
            let ours = (held.is_some() && was_own_call_record(ctx, key, bytes))
                || (key.ends_with("/window") && verified_window(ctx, key, bytes).is_some())
                || (holds_call_checkpoints(key) && fleet.and_then(|f| verified_checkpoint(f, key, bytes, &members)).is_some());
            if ours {
                if delete(key, *stamp) {
                    out.call_records += 1;
                }
            } else {
                unverifiable();
            }
        }
    }
    // Held until its window could no longer be presented anywhere (its end + 2·skew): past it a provider refuses the
    // mandate out of window whatever its checkpoint says, so there is nothing left to re-assert or revoke from memory.
    // Not `papaya::HashMap::retain`: on papaya 0.1.x it reads each entry through its tagged pointer, so after an
    // incremental resize the closure is handed bytes 4 off the entry (#799's review, H1; fixed upstream in 0.2.x).
    // `iter` reads the masked pointer: collect the dead terms under one guard, remove them one by one.
    let dead: Vec<String> = ctx.call_issuer.issued.pin().iter().filter(|(_, i)| over(i.until_ms.saturating_add(skew2))).map(|(t, _)| t.clone()).collect();
    for term in dead {
        // When it ended is remembered until its records are deleted: after a rotation they do not say so themselves, for the key they
        // were signed under counts no more.
        if let Some(i) = ctx.call_issuer.issued.pin().remove(&term) {
            ctx.call_issuer.ended.pin().insert(term, i.until_ms);
        }
    }
    let gone: Vec<String> = ctx.call_issuer.ended.pin().iter().filter(|(_, until_ms)| over(until_ms.saturating_add(skew2).saturating_add(drain_ms))).map(|(t, _)| t.clone()).collect();
    for term in gone {
        ctx.call_issuer.ended.pin().remove(&term);
    }
    ctx.call_issuer.journal.forget_ended(|term| ctx.call_issuer.issued.pin().contains_key(term));

    // `grant/`: this node's own issue records and its own door's markers and releases — only with
    // `collect_expired_records` on. The `call/` half above runs on a minting gateway too (#794's round-2 review, C3).
    if !ctx.config.collect_expired_records {
        ctx.call_issuer.call_records_collected.fetch_add(out.call_records as u64, Ordering::Relaxed);
        return out;
    }
    let mut grants: Grouped<String> = Default::default();
    for (key, bytes, stamp) in read("grant/") {
        let mut parts = key.splitn(4, '/');
        let (Some(_), Some(segment), Some(request)) = (parts.next(), parts.next(), parts.next()) else { continue };
        grants.entry(format!("grant/{segment}/{request}")).or_default().push((key, bytes, stamp));
    }
    for (n, (base, records)) in grants.into_iter().enumerate() {
        if n > 0 && n.is_multiple_of(COLLECT_PER_YIELD) {
            tokio::task::yield_now().await;
        }
        // As the issuer: `issued` and `checkpoint`, each signed under this node's key.
        // Under a key it has replaced too (#1219). Whoever kept such a key can write a grant that ended long ago over one that has not:
        // so nothing of a grant goes while this node remembers issuing it, nor before each checkpoint's own age says that its grant
        // has ended.
        let issued_key = format!("{base}/issued");
        if let Some((key, bytes, stamp)) = records.iter().find(|(k, _, _)| k.as_ref() == issued_key)
            && let Some((from, until)) = own_grant(ctx, &base, bytes)
            && ctx.grant_decisions_spent.held(&base, now_ms).is_none()
        {
            let floor = until.saturating_add(skew2).max(from.saturating_add(retention_ms));
            let of_grant = [format!("{base}/checkpoint"), super::grant_revocations::revocation_key(&base)];
            let beside: Vec<_> = records.iter().filter(|(k, _, _)| of_grant.iter().any(|of| of == k.as_ref())).map(|r| (r, own_grant_checkpoint(ctx, &base, &r.1))).collect();
            // Together, or the later pass would not find what is left: without the grant it is nobody's.
            let old = |at_ms: u64| now_ms > at_ms.saturating_add(GRANT_TTL_CAP_SECS * 1_000).saturating_add(skew2);
            if now_ms > floor && beside.iter().filter_map(|(_, at_ms)| *at_ms).all(old) {
                if delete(key, *stamp) {
                    out.grant_records += 1;
                }
                for ((k, _, st), at_ms) in beside {
                    if at_ms.is_none() {
                        unverifiable();
                    } else if delete(k, *st) {
                        out.grant_records += 1;
                    }
                }
            }
        }
        // As the node that refused: its refusal, once the request is over.
        let refused_key = format!("{base}/refused");
        if let Some((key, bytes, stamp)) = records.iter().find(|(k, _, _)| k.as_ref() == refused_key)
            && ctx.grant_decisions_spent.held(&base, now_ms).is_none()
            && let Some(at_ms) = super::grant_refusals::own_at(ctx, &base, bytes)
            && now_ms > at_ms.saturating_add(retention_ms).saturating_add(skew2)
            && delete(key, *stamp)
        {
            out.grant_records += 1;
        }
        // As a door: the use markers and releases this node signed — kept at least until the grant's own window
        // ends, whatever the retention (#794's round-2 review, C2): `GrantVerifier` caps no `grant:` window, so a
        // grant can outlive the retention, and a marker gone inside the window would let the grant be used again.
        for (key, bytes, stamp) in records.iter().filter(|(k, _, _)| k.contains("/used/")) {
            let Some((at_ms, until_ms)) = super::grant_use::own_record_at(ctx, key, bytes) else { continue };
            // The window from the door's own signed body (#794's round-3 review, D3): no ledger or journal needed.
            if now_ms > at_ms.saturating_add(retention_ms).max(until_ms).saturating_add(skew2) && delete(key, *stamp) {
                out.grant_records += 1;
            }
        }
    }
    ctx.call_issuer.call_records_collected.fetch_add(out.call_records as u64, Ordering::Relaxed);
    ctx.call_issuer.grant_records_collected.fetch_add(out.grant_records as u64, Ordering::Relaxed);
    out
}

/// When this node signed the checkpoint at `{base}/checkpoint` for the grant's scope, under today's key or one it has replaced since;
/// `None` for one that is not this node's.
fn own_grant_checkpoint(ctx: &TaskCtx, base: &str, bytes: &[u8]) -> Option<u64> {
    let request = base.rsplit('/').next()?;
    let signed: SignedRevocationCheckpoint = serde_json::from_slice(bytes).ok()?;
    let c = &signed.checkpoint;
    let ours = c.authority.as_str() == super::gateway_caller::node_principal(&ctx.node_id)
        && c.scope == format!("grant:{request}")
        && super::gateway_caller::signed_by_node_once(ctx, &sig::domain::MANDATE_CHECKPOINT, &ctx.node_id, &c.canonical_bytes(), &signed.signature.to_base64(), c.issued_at_ms);
    ours.then_some(c.issued_at_ms)
}

/// The window `(valid_from, valid_until)` of the grant at `{base}/issued`, verified at read: one this node signed, under today's key or one
/// it has replaced since, whose holder and term are its key's.
fn own_grant(ctx: &TaskCtx, base: &str, bytes: &[u8]) -> Option<(u64, u64)> {
    let g: SignedMandateGrant = serde_json::from_slice(bytes).ok()?;
    let m = &g.mandate;
    let ours = super::gateway_authority::grant_answers_key(m, base)
        && m.established_by.as_str() == super::gateway_caller::node_principal(&ctx.node_id)
        && super::gateway_caller::signed_by_node_once(ctx, &sig::domain::MANDATE_GRANT, &ctx.node_id, &m.canonical_bytes(), &g.signature.to_base64(), m.valid_from_ms);
    ours.then_some((m.valid_from_ms, m.valid_until_ms))
}

/// Start the collector, once per node, if `collect_expired_records` or `gateway_mint_call_mandates` is on: each
/// minute, through the timer seam. With only the mint on it collects the gateway's own `call/` records.
/// `false`: not started (off, or already running).
pub(crate) fn start_collector(ctx: &Arc<TaskCtx>) -> bool {
    // §9 O17: every minting gateway starts here, so its dispatch-side revokes find their context (`owner`).
    let _ = ctx.call_issuer.owner.set(Arc::downgrade(ctx));
    // The mint implies collecting the gateway's own `call/` records: that is the minting gateway's promise about its
    // own records (#794's round-2 review, C3). Everything else waits for `collect_expired_records`.
    if !ctx.config.collect_expired_records && !ctx.config.gateway_mint_call_mandates {
        return false;
    }
    if ctx.call_issuer.collector.swap(true, Ordering::AcqRel) {
        return false;
    }
    let ctx2 = Arc::clone(ctx);
    let mut shutdown = ctx.shutdown_tx.subscribe();
    ctx.spawn_task(async move {
        loop {
            tokio::select! {
                biased;
                _ = super::capability_ops::await_shutdown(&mut shutdown) => break,
                _ = mycelium_core::sim_seam::sleep_ms("authority/collect", COLLECT_INTERVAL_MS) => {}
            }
            let _ = collect(&ctx2, ctx2.hlc.moment()).await;
            trim(&ctx2).await;
        }
    });
    true
}

/// Start the re-assertion, once per minting gateway: a write at one of its own calls' checkpoint or revocation keys is taken
/// where the KV's prefix watch sees it, in a bounded queue; when the queue overflows, every held call is read again. **However often
/// a member writes over a call's records**, they are written again at once, then after 1 s, 2 s, 4 s and so on to 30 s
/// ([`Pace`](super::grant_revocations::Pace)).
pub(crate) fn start_reassertion(ctx: &Arc<TaskCtx>) {
    if ctx.call_issuer.watcher.swap(true, Ordering::AcqRel) {
        return;
    }
    let (tx, mut keys) = tokio::sync::mpsc::channel::<Arc<str>>(REASSERT_QUEUE);
    let lagged = Arc::new(AtomicBool::new(false));
    let raise = Arc::clone(&lagged);
    #[cfg(test)]
    let (queued, taken) = (Arc::clone(&ctx.call_issuer.reassert_wakes), Arc::clone(&ctx.call_issuer.reassert_wakes));
    let own = format!("{CALL_KEY_PREFIX}{}/", grant_holder_segment(&node_principal(&ctx.node_id)));
    let mut wake = mycelium_core::kv_handle::KvHandle::from_core(Arc::clone(&ctx.core)).subscribe_prefix_with_predicate(CALL_KEY_PREFIX, move |k: &str| {
        if !k.starts_with(own.as_str()) || !holds_call_checkpoints(k) {
            return false;
        }
        // Counted before the send, so `queued` is never behind a wake the task can take (#1064's review, N1).
        #[cfg(test)]
        queued.queued.fetch_add(1, Ordering::SeqCst);
        if mycelium_core::sim_seam::chan_try_send("authority/call-reassert", &tx, Arc::from(k)) != mycelium_core::sim_seam::ChanVerdict::Sent {
            // A refused wake stays counted as queued, and is taken by the walk over every held term (#1064's review, M1).
            #[cfg(test)]
            queued.refused.fetch_add(1, Ordering::SeqCst);
            raise.store(true, Ordering::Release);
        }
        true
    });
    let ctx2 = Arc::clone(ctx);
    let mut shutdown = ctx.shutdown_tx.subscribe();
    ctx.spawn_task(async move {
        let mut owed = Owed::default();
        let mut again: Option<u64> = None;
        loop {
            tokio::select! {
                biased;
                _ = super::capability_ops::await_shutdown(&mut shutdown) => break,
                changed = wake.changed() => { if changed.is_err() { break; } }
                _ = mycelium_core::sim_seam::sleep_ms("authority/call-reassert-again", again.unwrap_or_default()), if again.is_some() => {}
            }
            #[cfg(test)]
            let mut took = 0u64;
            if lagged.swap(false, Ordering::AcqRel) {
                #[cfg(test)]
                {
                    took += taken.refused.swap(0, Ordering::SeqCst);
                }
                owed.terms.extend(ctx2.call_issuer.issued_terms());
            }
            while let Ok(key) = keys.try_recv() {
                owed.terms.extend(call_key_names(&key).map(|(_, term)| term));
                #[cfg(test)]
                {
                    took += 1;
                }
            }
            again = owed.look(&ctx2, mycelium_core::sim_seam::mono_now_ns() / 1_000_000).await;
            #[cfg(test)]
            taken.taken.fetch_add(took, Ordering::SeqCst);
        }
    });
}

/// The calls whose records are to be looked at, and how often each that was written over may be written again.
#[derive(Default)]
struct Owed {
    terms: std::collections::BTreeSet<String>,
    paces: std::collections::HashMap<String, super::grant_revocations::Pace>,
}

impl Owed {
    /// Look at each, and write what is not there where its time has come; how long until the next is due. It yields every
    /// [`COLLECT_PER_YIELD`] terms, as the collector does, so a burst of writes over this gateway's records does not hold its worker.
    async fn look(&mut self, ctx: &TaskCtx, now_ms: u64) -> Option<u64> {
        let mut again: Option<u64> = None;
        for (n, term) in std::mem::take(&mut self.terms).into_iter().enumerate() {
            if n > 0 && n.is_multiple_of(COLLECT_PER_YIELD) {
                tokio::task::yield_now().await;
            }
            let mut waits = self.paces.get(&term).map_or(0, |p| p.wait(now_ms));
            if waits == 0 {
                if look_at(ctx, &term) == Found::Right {
                    if let Some(pace) = self.paces.get_mut(&term) {
                        pace.found_right(now_ms);
                    }
                    continue;
                }
                waits = self.paces.entry(term.clone()).or_default().written(now_ms);
            }
            again = Some(again.map_or(waits, |a| a.min(waits)));
            self.terms.insert(term);
        }
        if self.terms.is_empty() {
            self.paces.retain(|term, _| ctx.call_issuer.issued.pin().contains_key(term));
        }
        again
    }
}

/// Test hooks: the mint's durable writes, timed; a revoke's durable write held.
#[cfg(test)]
pub(crate) mod test_hooks {
    use std::sync::Mutex;
    /// Per gateway node: a revoke's durable write waits at [`super::finish_revoke`]'s start until its gate lets it
    /// through (§9 O10's tests: the forward goes out while the write is held; a crash between the two).
    pub(crate) static HOLD_REVOKE_WRITE: std::sync::LazyLock<papaya::HashMap<String, std::sync::Arc<RevokeGate>>> = std::sync::LazyLock::new(papaya::HashMap::new);
    /// One node's gate: the writes that reached it, and the permits that let them through.
    pub(crate) struct RevokeGate {
        permits: tokio::sync::Semaphore,
        reached: std::sync::atomic::AtomicUsize,
    }
    #[cfg_attr(not(feature = "compliance"), allow(dead_code))] // read by `call_cancel_tests`
    impl RevokeGate {
        /// How many revoke writes have reached the gate.
        pub(crate) fn reached(&self) -> usize {
            self.reached.load(std::sync::atomic::Ordering::SeqCst)
        }
        /// Let `n` writes through.
        pub(crate) fn release(&self, n: usize) {
            self.permits.add_permits(n);
        }
    }
    /// `node`'s revoke writes held at a gate while this lives; dropped, the gate is removed and lets every write by.
    pub(crate) struct HeldRevokeWrites {
        node: String,
        gate: std::sync::Arc<RevokeGate>,
    }
    impl std::ops::Deref for HeldRevokeWrites {
        type Target = RevokeGate;
        fn deref(&self) -> &RevokeGate {
            &self.gate
        }
    }
    impl Drop for HeldRevokeWrites {
        fn drop(&mut self) {
            HOLD_REVOKE_WRITE.pin().remove(&self.node);
            self.gate.permits.close();
        }
    }
    /// §9 O13: when this gateway reads `term`'s window as ended — what [`PendingRevoke::window_end_ms`] carries.
    #[cfg_attr(not(feature = "compliance"), allow(dead_code))] // read by `call_cancel_tests`
    pub(crate) fn window_end_ms(ctx: &super::TaskCtx, term: &str) -> Option<u64> {
        ctx.call_issuer.issued.pin().get(term).map(|i| i.until_ms.saturating_add(2 * super::skew_ms(ctx)))
    }
    /// `term`'s sequence as held, and the highest sequence this process wrote durably (`Issued::durable_seq`) — what
    /// tells a revoking checkpoint on disk from one the re-assertion put in the KV without an fsync (K1).
    #[cfg_attr(not(feature = "compliance"), allow(dead_code))] // read by `call_cancel_tests`
    pub(crate) fn seq_and_durable_seq(ctx: &super::TaskCtx, term: &str) -> Option<(u64, u64)> {
        ctx.call_issuer.issued.pin().get(term).map(|i| (i.seq, i.durable_seq))
    }
    /// A held term's `(seq, durable_seq)`, as [`seq_and_durable_seq`] reads it.
    pub(crate) type SeqAndDurable = Option<(u64, u64)>;
    /// What a test reads for "the revoke is held, not yet on disk": [`seq_and_durable_seq`] before and after a
    /// re-assertion driven here — the late drain of the mint's own wake, which may write the revoking checkpoint to the
    /// KV before its sync (K1), so the KV cannot say it. A held revoke of a call's first checkpoint reads
    /// `(Some((2, 1)), Some((2, 1)))`: held as issued, and a re-assertion is no durable write.
    #[cfg_attr(not(feature = "compliance"), allow(dead_code))] // read by `call_cancel_tests`, `call_not_sent_tests`
    pub(crate) fn durable_around_a_late_reassertion(ctx: &std::sync::Arc<super::TaskCtx>, term: &str) -> (SeqAndDurable, SeqAndDurable) {
        let before = seq_and_durable_seq(ctx, term);
        let _ = super::reassert(ctx, term);
        (before, seq_and_durable_seq(ctx, term))
    }
    /// How many records the re-assertion writes in an hour in which `member` writes over `term`'s every 250 ms.
    #[cfg(feature = "compliance")]
    pub(crate) async fn written_again_in_an_hour(ctx: &super::TaskCtx, term: &str, member: impl Fn()) -> u64 {
        let before = ctx.call_issuer.reasserted.load(std::sync::atomic::Ordering::Relaxed);
        let mut owed = super::Owed::default();
        for at_ms in (1_000_000..4_600_000).step_by(250) {
            member();
            owed.terms.insert(term.to_string());
            let _ = owed.look(ctx, at_ms).await;
        }
        ctx.call_issuer.reasserted.load(std::sync::atomic::Ordering::Relaxed) - before
    }
    /// #1054: the re-assertion's wakes — queued by its prefix watch (counted before the send, the queue's refusals
    /// among them), and taken (each one's re-assertion run, or a refused or dropped one covered by the walk over every
    /// held term).
    #[derive(Default)]
    pub(crate) struct ReassertWakes {
        pub(super) queued: std::sync::atomic::AtomicU64,
        pub(super) taken: std::sync::atomic::AtomicU64,
        /// Wakes the queue refused since the last walk; credited to `taken` once that walk has run.
        pub(super) refused: std::sync::atomic::AtomicU64,
    }
    /// Whether the re-assertion has handled every wake queued so far, and at least `at_least` — what a test waits for
    /// before it revokes, so the mint's own wake (queued by its checkpoint write) is not drained after `begin_revoke`
    /// and the revoking checkpoint is not written to the KV, and by `append_try` to the WAL, before its sync (K1, #1054).
    #[cfg_attr(not(feature = "compliance"), allow(dead_code))] // read by `call_cancel_tests`, `call_cancel_lane_tests`
    pub(crate) fn reassertion_drained(ctx: &super::TaskCtx, at_least: u64) -> bool {
        let w = &ctx.call_issuer.reassert_wakes;
        let queued = w.queued.load(std::sync::atomic::Ordering::SeqCst);
        queued >= at_least && w.taken.load(std::sync::atomic::Ordering::SeqCst) == queued
    }
    /// Hold `node`'s revoke writes at a gate until it is released or dropped.
    #[cfg_attr(not(feature = "compliance"), allow(dead_code))] // read by `call_cancel_tests`
    pub(crate) fn hold_revoke_writes(node: &crate::node_id::NodeId) -> HeldRevokeWrites {
        let gate = std::sync::Arc::new(RevokeGate { permits: tokio::sync::Semaphore::new(0), reached: std::sync::atomic::AtomicUsize::new(0) });
        HOLD_REVOKE_WRITE.pin().insert(node.to_string(), std::sync::Arc::clone(&gate));
        HeldRevokeWrites { node: node.to_string(), gate }
    }
    pub(super) async fn before_revoke_write(node: &crate::node_id::NodeId) {
        let gate = HOLD_REVOKE_WRITE.pin().get(&node.to_string()).cloned();
        if let Some(gate) = gate {
            gate.reached.fetch_add(1, std::sync::atomic::Ordering::SeqCst);
            if let Ok(permit) = gate.permits.acquire().await {
                permit.forget();
            }
        }
    }
    /// Per gateway node: how many of its next revoke writes are refused as not durable, as a disk that refuses one
    /// write and takes the next (ER26: a cancel the disk refused, then one it recorded).
    pub(crate) static REFUSE_REVOKE_WRITES: std::sync::LazyLock<papaya::HashMap<String, std::sync::Arc<std::sync::atomic::AtomicUsize>>> =
        std::sync::LazyLock::new(papaya::HashMap::new);
    pub(super) fn refuse_revoke_write(node: &crate::node_id::NodeId) -> bool {
        let Some(left) = REFUSE_REVOKE_WRITES.pin().get(&node.to_string()).cloned() else { return false };
        left.fetch_update(std::sync::atomic::Ordering::SeqCst, std::sync::atomic::Ordering::SeqCst, |n| n.checked_sub(1)).is_ok()
    }
    /// Per node: how long each mint's two durable writes took.
    pub(crate) static RECORD_LATENCIES: Mutex<Vec<(String, std::time::Duration)>> = Mutex::new(Vec::new());
    pub(super) fn note_record_latency(node: &crate::node_id::NodeId, d: std::time::Duration) {
        RECORD_LATENCIES.lock().unwrap_or_else(|e| e.into_inner()).push((node.to_string(), d));
    }
    #[cfg_attr(not(feature = "compliance"), allow(dead_code))] // read by `call_mint_tests`
    pub(crate) fn record_latencies(node: &crate::node_id::NodeId) -> Vec<std::time::Duration> {
        let node = node.to_string();
        RECORD_LATENCIES.lock().unwrap_or_else(|e| e.into_inner()).iter().filter(|(n, _)| *n == node).map(|(_, d)| *d).collect()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// **What a `window` record signs is what the vectors state**, made without this code.
    #[test]
    fn a_window_records_payload_is_the_vectors() {
        let file: serde_json::Value = serde_json::from_str(include_str!("../../tests/fixtures/sig-v3/call__window.json")).unwrap();
        for vector in file["vectors"].as_array().unwrap() {
            let window: CallWindow = serde_json::from_value(vector["states"].clone()).unwrap();
            let ours: String = window_payload(&window).iter().map(|b| format!("{b:02x}")).collect();
            assert_eq!(ours, vector["payload_hex"].as_str().unwrap());
        }
    }

    /// The key shapes the collector and the re-assertion read: only `call/{node segment}/{term}/{leaf}`.
    #[test]
    fn a_call_key_names_its_gateway_and_term_and_nothing_else_does() {
        assert_eq!(call_key_names("call/node:127.0.0.1:7000/c9/window"), Some(("node:127.0.0.1:7000".into(), "c9".into())));
        assert_eq!(call_key_names(&call_window_key("node:127.0.0.1:7000", "c9")), Some(("node:127.0.0.1:7000".into(), "c9".into())));
        for bad in ["call/node:127.0.0.1:7000/c9", "call/node:127.0.0.1:7000//window", "call/node:a/c9/window/x", "grant/node:a/c9/window", "call/746f6b656e3a67772f61/c9/window"] {
            assert_eq!(call_key_names(bad), None, "{bad}");
        }
    }
}
