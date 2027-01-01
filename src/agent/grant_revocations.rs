//! **A grant's revocation, kept where a member cannot undo it** (#1167). The gossip store lets any member write over a record or
//! delete it, and a deleted record is not told to a node that was away. So a revocation is written twice, and the node that made it
//! keeps writing it:
//!
//! - sequence 2 over the grant's checkpoint, which a store at its live-entry cap takes too, since a value is there already;
//! - the same record at a key of its own ([`revocation_key`]). **Whatever stands there ends the grant for a new call**, a deletion too:
//!   a door lets a call through only where nothing was ever written. So hiding the revocation there is itself a refusal. Work under way is
//!   stopped by the issuer's signature alone.
//!
//! The issuing node re-asserts both while the grant stands, from its own journal, after a restart as well ([`start`]), and takes up a
//! revocation of its own that it finds in the store and does not remember ([`adopt`]). A provider remembers a deletion at the key
//! ([`GrantEndings`]), which the store forgets after a while.
//!
//! **Where the issuing node's store has no room** for a value at the second key, a deletion is written there, which a store always takes and
//! which refuses as well; the signed one follows when there is room.
//!
//! **What it costs under a member that keeps writing:** each grant is put right at once, then after 1 s, 2 s, 4 s and so on to 30 s, two
//! frames each time: about 250 in an hour for each grant under attack, whatever the member's own rate. It rests at a slow pace safely: what the
//! member writes at the key refuses too.
//!
//! **What stays open.** A member deletes the record at the second key and writes the grant's first checkpoint back, while a provider is away: the
//! deletion is not told to the provider, and the checkpoint says that nothing is revoked. It is put right when the issuing node writes
//! again, so it stays only where that node is down; is back without `[persistence]` and finds its revocation nowhere; or has a full
//! store, whose second key then holds a deletion itself. And a provider that starts empty and pulls first from a dishonest member. The
//! revocation is hidden there until an honest answer comes or the grant ends.

use super::{gateway_caller, TaskCtx};
use crate::mandate::authority::{RevocationCheckpoint, SignedRevocationCheckpoint};
use crate::mandate::grant::{GRANT_SCOPE_PREFIX, GRANT_TTL_CAP_SECS};
use crate::node_id::NodeId;
use mycelium_core::sig;
use std::collections::HashMap;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::Arc;

/// The key of the revocation of the grant at `base` (`grant/{holder segment}/{request}`).
pub(crate) fn revocation_key(base: &str) -> String {
    format!("{base}/revoked")
}

/// The base of the grant whose revocation key is `key`.
fn base_of(key: &str) -> Option<&str> {
    key.strip_prefix("grant/").filter(|rest| rest.matches('/').count() == 2)?;
    key.strip_suffix("/revoked")
}

/// Whether a revocation may be written at `key`: a grant's revocation key, or its checkpoint's.
pub(crate) fn holds_revocations(key: &str) -> bool {
    key.ends_with("/revoked") || key.ends_with("/checkpoint")
}

/// What the store holds at `key`, with its stamp: `None` where nothing was ever written, no data for a deletion (which `kv_get` reads as
/// nothing there).
pub(crate) fn entry(ctx: &TaskCtx, key: &str) -> Option<(u64, Option<bytes::Bytes>)> {
    ctx.kv_state.store.pin().get(key).map(|e| (e.timestamp, e.data.clone()))
}

/// **Has anything been written at the revocation key of the grant at `base`**, as far as this node knows?
pub(crate) fn is_barred(ctx: &TaskCtx, base: &str) -> bool {
    let key = revocation_key(base);
    entry(ctx, &key).is_some() || ctx.grant_uses.remembers_ended(&key)
}

/// The checkpoint in `bytes`, if `issuer` signed it for the grant of `request`, under a key of `issuer`'s that counts today.
pub(crate) fn checkpoint_by(ctx: &TaskCtx, request: &str, issuer: &NodeId, bytes: &[u8]) -> Option<RevocationCheckpoint> {
    let signed = serde_json::from_slice::<SignedRevocationCheckpoint>(bytes).ok()?;
    let c = &signed.checkpoint;
    let verified = c.authority.as_str() == gateway_caller::node_principal(issuer)
        && c.scope == format!("{GRANT_SCOPE_PREFIX}{request}")
        && gateway_caller::signed_by_node(ctx, &sig::domain::MANDATE_CHECKPOINT, issuer, &c.canonical_bytes(), &signed.signature.to_base64());
    verified.then_some(signed.checkpoint)
}

/// The revocation in `bytes`: [`checkpoint_by`] `issuer`, naming the grant's term.
fn revocation_by(ctx: &TaskCtx, request: &str, issuer: &NodeId, bytes: &[u8]) -> Option<RevocationCheckpoint> {
    checkpoint_by(ctx, request, issuer, bytes).filter(|c| c.revoked.iter().any(|term| term.as_str() == request))
}

/// The two keys a revocation is written at.
fn keys_of(base: &str) -> [String; 2] {
    [revocation_key(base), format!("{base}/checkpoint")]
}

/// **The revocation of the grant at `base`, as `issuer` signed it**, at either key. Nothing else is shown as one.
pub(crate) fn revocation_of(ctx: &TaskCtx, base: &str, issuer: &NodeId) -> Option<RevocationCheckpoint> {
    let request = base.rsplit('/').next()?;
    keys_of(base).iter().find_map(|k| entry(ctx, k)?.1.and_then(|b| revocation_by(ctx, request, issuer, &b)))
}

/// Whether both records of this node's revocation of the grant at `base` stand as it signs them today.
pub(crate) fn stands_whole(ctx: &TaskCtx, base: &str) -> bool {
    let request = base.rsplit('/').next().unwrap_or_default();
    keys_of(base).iter().all(|k| entry(ctx, k).and_then(|(_, b)| b).is_some_and(|b| revocation_by(ctx, request, &ctx.node_id, &b).is_some()))
}

/// This node's signed revocation of the grant at `base`, made at `at_ms`; `None` without an identity. Signed again it bears the same time, so
/// that whoever goes by it, this node included, lets go of it when the grant is over.
pub(crate) fn sign(ctx: &TaskCtx, base: &str, at_ms: u64) -> Option<SignedRevocationCheckpoint> {
    let request = base.rsplit('/').next()?;
    let tls = ctx.tls.get()?;
    // The issue wrote sequence 1 with nothing revoked; this is 2, and there is no third.
    let checkpoint = RevocationCheckpoint {
        authority: crate::mandate::PrincipalId::new(gateway_caller::node_principal(&ctx.node_id))?,
        scope: format!("{GRANT_SCOPE_PREFIX}{request}"),
        seq: 2,
        issued_at_ms: at_ms,
        revoked: std::iter::once(crate::mandate::TermId::new(request)?).collect(),
    };
    SignedRevocationCheckpoint::sign(checkpoint, &sig::SecretKey::ed25519(&tls.signing_key()), tls.fleet()).ok()
}

/// How often everything is looked at with nothing having been written: a key this node has replaced since ends its signature.
const LOOK_MS: u64 = 30_000;
/// The longest wait between two re-assertions of one grant.
const WAIT_AT_MOST_MS: u64 = 30_000;
/// The least time between two looks: one writes for the many that came in between.
const GAP_MS: u64 = 250;

/// **How often a record is written again under a member that keeps writing over it**: at once, then after 1 s, 2 s, 4 s and so on to
/// [`WAIT_AT_MOST_MS`]; and at once again after a minute of quiet. On any clock that does not go back. For whoever keeps records of its
/// own in the shared store, with [`entry`] and [`put_right`].
#[derive(Default)]
pub(crate) struct Pace {
    next_ms: u64,
    wait_ms: u64,
}

impl Pace {
    /// How long until it may be written; `0`: now.
    pub(crate) fn wait(&self, now_ms: u64) -> u64 {
        self.next_ms.saturating_sub(now_ms)
    }

    /// It was written now; how long until it may be again.
    pub(crate) fn written(&mut self, now_ms: u64) -> u64 {
        self.wait_ms = (self.wait_ms * 2).clamp(1_000, WAIT_AT_MOST_MS);
        self.next_ms = now_ms + self.wait_ms;
        self.wait_ms
    }

    /// It was found as it should be.
    pub(crate) fn found_right(&mut self, now_ms: u64) {
        if now_ms > self.next_ms.saturating_add(60_000) {
            self.wait_ms = 0;
        }
    }
}

/// Write `value` at each of `keys` that is not `right`, over whatever is there, a value stamped ahead of this node's clock too; how many
/// the store took.
pub(crate) fn put_right<const N: usize>(ctx: &TaskCtx, keys: &[String; N], right: [bool; N], value: &bytes::Bytes) -> u64 {
    let mut written = 0;
    for (key, _) in keys.iter().zip(right).filter(|(_, right)| !right) {
        // Its answer is whether the message was queued. One that was not is told to the others by anti-entropy.
        let _ = mycelium_core::ops::kv_set_over(ctx, Arc::from(key.as_str()), value.clone());
        written += u64::from(entry(ctx, key).is_some_and(|(_, held)| held.as_ref() == Some(value)));
    }
    written
}

/// **Make `value` stand at `key`, where it was just written**: read back, and written again over what another member put there in between,
/// a few times. Whether it stands. For whoever answers that a record is written: the write's own answer does not say that a newer one
/// won, for it takes its stamp before it waits for the disk.
pub(crate) fn stands(ctx: &TaskCtx, key: &str, value: &bytes::Bytes) -> bool {
    let held = || entry(ctx, key).is_some_and(|(_, held)| held.as_ref() == Some(value));
    for _ in 0..8 {
        if held() {
            return true;
        }
        let _ = mycelium_core::ops::kv_set_over(ctx, Arc::from(key), value.clone());
    }
    held()
}

/// Write this node's revocation of the grant at `base`, made at `at_ms`, where it does not stand; `false` without an identity.
pub(crate) fn write_again(ctx: &TaskCtx, base: &str, at_ms: u64) -> bool {
    let Some(ours) = sign(ctx, base, at_ms).and_then(|s| serde_json::to_vec(&s).ok()) else { return false };
    let (keys, request) = (keys_of(base), base.rsplit('/').next().unwrap_or_default());
    let right = keys.each_ref().map(|k| entry(ctx, k).and_then(|(_, b)| b).is_some_and(|b| revocation_by(ctx, request, &ctx.node_id, &b).is_some()));
    ctx.grant_decisions_spent.reasserted.fetch_add(put_right(ctx, &keys, right, &bytes::Bytes::from(ours)), Ordering::Relaxed);
    // No room for it, and nothing there: the deletion, again where the store has dropped the one before.
    if !is_barred(ctx, base) {
        let _ = mycelium_core::ops::kv_delete(ctx, Arc::from(keys[0].as_str()));
    }
    true
}

/// How one revoked grant stands with the re-assertion.
#[derive(Default)]
struct Kept {
    /// The two entries as last found right, by their stamps, and the key they were checked under: not verified again while neither moves.
    right: Option<([u64; 2], [u8; 32])>,
    pace: Pace,
}

/// Look at every grant this node has revoked and that still stands, and write what is not there; when to look again.
fn pass(ctx: &TaskCtx, kept: &mut HashMap<String, Kept>, now_ms: u64) -> u64 {
    let revoked = ctx.grant_decisions_spent.revoked(ctx.hlc.decision_now_ms());
    kept.retain(|base, _| revoked.contains_key(base));
    let Some(tls) = ctx.tls.get() else { return LOOK_MS };
    let today = tls.signing_key().verifying_key().to_bytes();
    let mut again = LOOK_MS;
    for (base, at_ms) in revoked {
        let k = kept.entry(base.clone()).or_default();
        let request = base.rsplit('/').next().unwrap_or_default();
        let keys = keys_of(&base);
        let found = keys.each_ref().map(|key| entry(ctx, key));
        let stamps = found.each_ref().map(|f| f.as_ref().map_or(0, |(stamp, _)| *stamp));
        if k.right == Some((stamps, today)) {
            continue;
        }
        let right = found.map(|f| f.and_then(|(_, b)| b).is_some_and(|b| revocation_by(ctx, request, &ctx.node_id, &b).is_some()));
        if right == [true, true] {
            k.right = Some((stamps, today));
            k.pace.found_right(now_ms);
            continue;
        }
        if k.pace.wait(now_ms) > 0 {
            again = again.min(k.pace.wait(now_ms));
            continue;
        }
        if !write_again(ctx, &base, at_ms) {
            continue;
        }
        tracing::warn!(key = base, whole = stands_whole(ctx, &base), "a revocation this node made does not stand as it wrote it; it is written again");
        again = again.min(k.pace.written(now_ms));
    }
    again
}

/// The records looked at and found to be nothing, by their stamps, under the keys they were checked with: each is verified once, however
/// often something else is written.
#[derive(Default)]
struct Seen<K> {
    checked_with: K,
    stamps: HashMap<Arc<str>, u64>,
}

impl<K: Default + PartialEq> Seen<K> {
    /// Start over where the keys are others.
    fn with(&mut self, keys: K) {
        if self.checked_with != keys {
            *self = Self { checked_with: keys, stamps: HashMap::new() };
        }
    }
}

/// With this many revocations kept, none is taken up that this node does not remember making: whoever holds one can copy it under made-up
/// holders.
const ADOPTED_AT_MOST: usize = 4_096;

/// **Take up this node's own revocations that it does not remember**: a node without `[persistence]` that is back, or whose journal did not take
/// one. Its signature under a key that counts today is its word; any other record here is nobody's. Each record is checked once.
fn adopt(ctx: &TaskCtx, seen: &mut Seen<[u8; 32]>) {
    let Some(tls) = ctx.tls.get() else { return };
    seen.with(tls.signing_key().verifying_key().to_bytes());
    let now_ms = ctx.hlc.decision_now_ms();
    let mine = ctx.grant_decisions_spent.revoked(now_ms);
    let mut room = ADOPTED_AT_MOST.saturating_sub(mine.len());
    let mut stamps = HashMap::new();
    for (key, _) in crate::store::scan_kv_prefix(&ctx.kv_state, "grant/").into_iter().filter(|(key, _)| holds_revocations(key)) {
        let Some((base, _)) = key.rsplit_once('/').filter(|(base, _)| base.matches('/').count() == 2 && !mine.contains_key(*base)) else { continue };
        let Some((stamp, Some(bytes))) = entry(ctx, &key) else { continue };
        if seen.stamps.get(&key) != Some(&stamp) {
            if room == 0 {
                continue; // looked at again when there is
            }
            let request = base.rsplit('/').next().unwrap_or_default();
            if let Some(c) = revocation_by(ctx, request, &ctx.node_id, &bytes) {
                // No grant stands longer than this after its revocation.
                let until_ms = c.issued_at_ms.saturating_add(GRANT_TTL_CAP_SECS * 1_000);
                if until_ms > now_ms {
                    room -= 1;
                    tracing::info!(key = base, "a revocation this node signed and does not remember: it is kept again");
                    ctx.grant_decisions_spent.hold_revoked(base, until_ms, c.issued_at_ms, now_ms);
                    continue;
                }
            }
        }
        stamps.insert(key, stamp);
    }
    seen.stamps = stamps;
}

/// Start the re-assertion: at once, for what was revoked before this start, and with every write at one of the keys.
pub(crate) fn start(ctx: &Arc<TaskCtx>) {
    let mut wake = mycelium_core::kv_handle::KvHandle::from_core(Arc::clone(&ctx.core))
        .subscribe_prefix_with_predicate("grant/", holds_revocations);
    let (ctx2, mut shutdown) = (Arc::clone(ctx), ctx.shutdown_tx.subscribe());
    ctx.spawn_task(async move {
        let (mut kept, mut seen) = (HashMap::new(), Seen::default());
        loop {
            adopt(&ctx2, &mut seen);
            let again = pass(&ctx2, &mut kept, mycelium_core::sim_seam::mono_now_ns() / 1_000_000);
            tokio::select! { biased;
                _ = super::capability_ops::await_shutdown(&mut shutdown) => return,
                changed = wake.changed() => { if changed.is_err() { return; } }
                _ = mycelium_core::sim_seam::sleep_ms("grants/reassert", again) => {}
            }
            tokio::select! { biased;
                _ = super::capability_ops::await_shutdown(&mut shutdown) => return,
                _ = mycelium_core::sim_seam::sleep_ms("grants/reassert-gap", GAP_MS) => {}
            }
        }
    });
}

/// Is `c`, found at `key`, a checkpoint for the grant that key names, by a node this one takes grants from? Asked before the signature is checked: what
/// is verified is kept by the authority's view for good, and any member can sign a record of its own about a grant nobody issued.
pub(crate) fn concerns_a_grant(authority: &super::gateway_authority::ExecutionAuthority, key: &str, c: &RevocationCheckpoint) -> bool {
    let Some(request) = key.rsplit_once('/').and_then(|(base, _)| base.rsplit('/').next()) else { return false };
    c.scope.strip_prefix(GRANT_SCOPE_PREFIX) == Some(request) && authority.takes_grants_from(request, &c.authority)
}

/// How many arrived records wait to be read, and how long one may be: a signed checkpoint that names one term is under 1 KiB.
const ARRIVALS_QUEUE: usize = 1_024;
const LONGEST_REVOCATION: usize = 4_096;
/// What the JSON of a checkpoint holds that revokes something, and the first one of a mandate does not.
const REVOKES: &[u8] = br#""revoked":[""#;

/// **Read each revocation as it arrives** ([`mycelium_core::arrivals`]) at `keys` under `prefix`, and offer it to `authority`, which verifies it
/// and stops the work under it. By the time the store is read a member may have written over it; and it may have lost there to the member's record, or
/// found no room. `concerns`: whether the record at this key is one this node has a use for. What finds the queue full is counted (`/stats`
/// `kv_arrivals_missed`) and is left to the readers of the store ([`feed`], `feed_call_checkpoints`), and to the next time its owner writes it.
pub(crate) fn read_on_arrival(
    ctx: &Arc<TaskCtx>,
    authority: Arc<super::gateway_authority::ExecutionAuthority>,
    stream: &'static str,
    prefix: &str,
    keys: fn(&str) -> bool,
    concerns: fn(&super::gateway_authority::ExecutionAuthority, &str, &RevocationCheckpoint) -> bool,
) {
    // Only what names something revoked takes a place in the queue, as its owner writes it: not the first checkpoint, junk or a deletion.
    let wants = move |key: &str, value: Option<&[u8]>| keys(key) && value.is_some_and(|v| v.windows(REVOKES.len()).any(|w| w == REVOKES));
    let wanted = mycelium_core::arrivals::Wanted { stream, prefix: Arc::from(prefix), wants: Arc::new(wants), largest: LONGEST_REVOCATION, queue: ARRIVALS_QUEUE };
    let mut arrivals = mycelium_core::arrivals::observe(&ctx.kv_state, wanted);
    let (ctx2, mut shutdown) = (Arc::clone(ctx), ctx.shutdown_tx.subscribe());
    ctx.spawn_task(async move {
        loop {
            let mut arrived = tokio::select! { biased;
                _ = super::capability_ops::await_shutdown(&mut shutdown) => return,
                first = arrivals.next() => { if first.is_none() { return; } first }
            };
            // The member keys once for so many, and only where there is something to verify.
            let mut members = None;
            for n in 1.. {
                let Some(a) = arrived else { break };
                let signed = a.value.and_then(|v| serde_json::from_slice::<SignedRevocationCheckpoint>(&v).ok());
                if let Some(s) = signed.filter(|s| {
                    let c = &s.checkpoint;
                    !c.revoked.is_empty() && !authority.knows_revoked(c) && concerns(&authority, &a.key, c)
                }) {
                    let members = members.get_or_insert_with(|| super::gateway_member_keys(&ctx2));
                    let _offered = authority.offer_checkpoint(&s, ctx2.hlc.decision_now_ms(), super::fleet_of(&ctx2), members);
                    // Not where the reader of the store was first, in between.
                    #[cfg(test)]
                    authority.told_on_arrival.fetch_add(u64::from(authority.knows_revoked(&s.checkpoint) && !matches!(_offered, crate::mandate::authority::CheckpointOffer::Replayed { .. })), Ordering::Relaxed);
                }
                arrived = if n < FEED_AT_ONCE { arrivals.try_next() } else { None };
            }
            tokio::task::yield_now().await;
        }
    });
}

/// How many records are verified before the grants with running work are looked at again.
const FEED_AT_ONCE: usize = 64;

/// **What stops a revoked grant's running work**: every revocation that arrives is offered to `authority`. A task of its own, which waits for
/// nothing else, and the grants of running work go first, again after every [`FEED_AT_ONCE`] of the others: what a member can cause in
/// numbers, as deletions or forged checkpoints at made-up keys, is not in its way.
pub(crate) fn feed(ctx: &Arc<TaskCtx>, authority: Arc<super::gateway_authority::ExecutionAuthority>) {
    let mut wake = mycelium_core::kv_handle::KvHandle::from_core(Arc::clone(&ctx.core)).subscribe_prefix_with_predicate("grant/", holds_revocations);
    let (ctx2, mut shutdown) = (Arc::clone(ctx), ctx.shutdown_tx.subscribe());
    ctx.spawn_task(async move {
        let mut seen = Seen::default();
        loop {
            tokio::select! { biased;
                _ = super::capability_ops::await_shutdown(&mut shutdown) => return,
                changed = wake.changed() => { if changed.is_err() { return; } }
            }
            feed_all(&ctx2, &authority, &mut seen).await;
        }
    });
}

/// Offer every checkpoint and revocation under `grant/` that `authority` does not hold; one it refused, not again while it stays as it is.
async fn feed_all(ctx: &TaskCtx, authority: &super::gateway_authority::ExecutionAuthority, seen: &mut Seen<HashMap<NodeId, crate::knowledge::issuer::MemberKeys>>) {
    seen.with(super::gateway_member_keys(ctx));
    let mut stamps = HashMap::new();
    let mut offered = 0usize;
    super::gateway_authority::feed_running_grants(ctx, authority);
    for (key, _) in crate::store::scan_kv_prefix(&ctx.kv_state, "grant/").into_iter().filter(|(key, _)| holds_revocations(key)) {
        let Some((stamp, Some(bytes))) = entry(ctx, &key) else { continue };
        if seen.stamps.get(&key) != Some(&stamp) {
            // One the view holds already is not verified again (#678's review, finding 4).
            let Some(signed) = serde_json::from_slice::<SignedRevocationCheckpoint>(&bytes).ok().filter(|s| {
                let c = &s.checkpoint;
                !authority.holds_checkpoint(&c.authority, &c.scope, c.seq)
            }) else { continue };
            if concerns_a_grant(authority, &key, &signed.checkpoint) {
                let _ = authority.offer_checkpoint(&signed, ctx.hlc.decision_now_ms(), super::fleet_of(ctx), &seen.checked_with);
                offered += 1;
            }
            if offered > 0 && offered.is_multiple_of(FEED_AT_ONCE) {
                tokio::task::yield_now().await;
                super::gateway_authority::feed_running_grants(ctx, authority);
            }
        }
        stamps.insert(key, stamp);
    }
    seen.stamps = stamps;
}

/// How many written keys are queued before the whole store is read instead.
const ENDINGS_QUEUE: usize = 4_096;
/// How many bytes of keys go into one entry of the journal, one synced write.
const ENDINGS_BATCH_BYTES: usize = 64 * 1024;
/// The longest key of a deletion that is remembered. A grant's is shorter: its holder is a node, or `token:{issuer}/{name}` in hex, each
/// name at most 128 bytes (`tls::valid_client_segment`), and no grant is issued on a request whose id is longer than 256 bytes or not printable
/// (`malformed_request_id`).
const GRANT_KEY_AT_MOST: usize = 1_024;

/// **The deletions at revocation keys, for a provider to remember**: the store drops a deletion after a while, sooner than a grant may
/// end. The keys are taken where the watch sees them written; where the queue was full, and at the start, the store is read whole.
pub(crate) struct GrantEndings {
    keys: tokio::sync::mpsc::Receiver<Arc<str>>,
    read_all: Arc<AtomicBool>,
    wake: tokio::sync::watch::Receiver<u64>,
}

impl GrantEndings {
    /// Remember them, in a task of its own: each batch waits for the disk.
    pub(crate) fn start(ctx: &Arc<TaskCtx>) {
        let mut endings = Self::subscribe(ctx);
        let (ctx2, mut shutdown) = (Arc::clone(ctx), ctx.shutdown_tx.subscribe());
        ctx.spawn_task(async move {
            loop {
                tokio::select! { biased;
                    _ = super::capability_ops::await_shutdown(&mut shutdown) => return,
                    _ = endings.remember(&ctx2) => {}
                }
                tokio::select! { biased;
                    _ = super::capability_ops::await_shutdown(&mut shutdown) => return,
                    changed = endings.wake.changed() => { if changed.is_err() { return; } }
                }
            }
        });
    }

    /// Subscribe to the revocation keys.
    fn subscribe(ctx: &Arc<TaskCtx>) -> Self {
        let (tx, keys) = tokio::sync::mpsc::channel(ENDINGS_QUEUE);
        let read_all = Arc::new(AtomicBool::new(true));
        let raise = Arc::clone(&read_all);
        let wake = mycelium_core::kv_handle::KvHandle::from_core(Arc::clone(&ctx.core)).subscribe_prefix_with_predicate("grant/", move |k: &str| {
            let revoked = k.ends_with("/revoked");
            if revoked && mycelium_core::sim_seam::chan_try_send("authority/grant-endings", &tx, Arc::from(k)) != mycelium_core::sim_seam::ChanVerdict::Sent {
                raise.store(true, Ordering::Release);
            }
            revoked
        });
        Self { keys, read_all, wake }
    }

    /// Remember every deletion there is to hear of, on this node's disk where it has one.
    async fn remember(&mut self, ctx: &TaskCtx) {
        let mut keys: Vec<Arc<str>> = Vec::new();
        if self.read_all.swap(false, Ordering::AcqRel) {
            while self.keys.try_recv().is_ok() {}
            keys.extend(ctx.kv_state.store.pin().iter().filter(|(k, e)| e.data.is_none() && base_of(k).is_some()).map(|(k, _)| Arc::clone(k)));
        }
        while let Ok(key) = self.keys.try_recv() {
            keys.push(key);
        }
        // Printable, too, as a grant's key is: anything else takes six bytes for one in the journal.
        keys.retain(|key| key.len() <= GRANT_KEY_AT_MOST && key.bytes().all(|b| b.is_ascii_graphic()) && base_of(key).is_some() && entry(ctx, key).is_some_and(|(_, data)| data.is_none()));
        keys.sort_unstable();
        keys.dedup();
        let mut keys = keys.into_iter().peekable();
        while keys.peek().is_some() {
            let (mut batch, mut bytes) = (Vec::new(), 0);
            while bytes < ENDINGS_BATCH_BYTES && let Some(key) = keys.next() {
                bytes += key.len();
                batch.push(key.to_string());
            }
            let now_ms = ctx.hlc.decision_now_ms();
            if let Err(e) = ctx.grant_uses.remember_ended(batch, now_ms, now_ms.saturating_add(GRANT_TTL_CAP_SECS * 1_000)).await {
                tracing::warn!(error = %e, "deletions at grants' revocation keys are remembered in memory only: this node's journal did not take them");
            }
        }
    }
}

#[cfg(all(test, feature = "compliance"))]
mod tests {
    use super::*;

    /// **What is taken from the arrivals is what this library writes as a revocation**, and not the first checkpoint beside it.
    #[test]
    fn a_revocation_is_told_by_its_json() {
        let of = |revoked: &[&str]| serde_json::to_vec(&RevocationCheckpoint {
            authority: crate::mandate::PrincipalId::new("node:127.0.0.1:1").unwrap(), scope: "grant:r1".into(), seq: 2, issued_at_ms: 1,
            revoked: revoked.iter().map(|t| crate::mandate::TermId::new(*t).unwrap()).collect(),
        }).unwrap();
        let tells = |json: Vec<u8>| json.windows(REVOKES.len()).any(|w| w == REVOKES);
        assert_eq!((tells(of(&["r1"])), tells(of(&[]))), (true, false));
    }

    /// **A member that writes without end costs a bounded number of frames** (#1167): at once, then after 1, 2, 4, 8, 16 and each 30 s; and
    /// a grant left alone for a minute is put right at once again. What stands as it should is not written.
    #[tokio::test]
    async fn the_re_assertion_slows_down_under_a_member_that_keeps_writing() {
        let port = crate::test_util::alloc_port();
        let dir = std::env::temp_dir().join(format!("grant-reassert-{port}"));
        let mut cfg = crate::GossipConfig::default();
        cfg.bind_port = port;
        let mut tls = crate::TlsConfig::default();
        tls.auto_cert_dir = dir.clone();
        cfg.tls = Some(tls);
        let a = crate::GossipAgent::new(NodeId::new("127.0.0.1", port).unwrap(), cfg);
        a.start().await.unwrap();
        let ctx = &a.task_ctx;
        let base = "grant/node:127.0.0.1:1/r1";
        let now = ctx.hlc.decision_now_ms();
        ctx.grant_decisions_spent.hold_revoked(base, now + 3_600_000, now, now);
        let written = || ctx.grant_decisions_spent.reasserted.load(Ordering::Relaxed);
        let mut kept = HashMap::new();
        pass(ctx, &mut kept, 1_000_000);
        assert_eq!((written(), stands_whole(ctx, base)), (2, true), "both, at once");
        pass(ctx, &mut kept, 1_000_100);
        assert_eq!(written(), 2, "and no more while they stand");
        let hour = |from: u64, kept: &mut HashMap<String, Kept>| {
            let before = written();
            for t in (0..3_600_000).step_by(250) {
                let _ = a.kv().set(format!("{base}/checkpoint"), bytes::Bytes::from_static(b"{}"));
                let _ = a.kv().delete(revocation_key(base));
                pass(ctx, kept, from + t);
            }
            written() - before
        };
        let in_an_hour = hour(1_001_000, &mut kept);
        a.shutdown().await;
        let _ = std::fs::remove_dir_all(&dir);
        assert!((230..=260).contains(&in_an_hour), "{in_an_hour}");
    }

    /// **A deletion at the revocation key refuses by itself** (#1167), before anything remembers it: this node has no execution authority, so no
    /// memory of deletions runs. A key that was never written does not refuse.
    #[test]
    fn a_deletion_in_the_store_bars_without_the_memory_of_it() {
        let a = crate::GossipAgent::new(NodeId::new("127.0.0.1", 0).unwrap(), crate::GossipConfig::default());
        let base = "grant/node:127.0.0.1:1/r1";
        let before = is_barred(&a.task_ctx, base);
        let _ = a.kv().delete(revocation_key(base));
        assert_eq!((before, is_barred(&a.task_ctx, base), a.task_ctx.grant_uses.remembers_ended(&revocation_key(base))), (false, true, false));
    }

    /// **A revocation is kept as long as its grant can stand, however often it is made again** (#1167, the reviewer's probe): it bears the time
    /// it was first made, so that this node, which takes up its own from the store, does not begin another hour with each. And what is taken
    /// up has a bound. Seen failing first: 340 minutes on, it was still kept and written.
    #[tokio::test]
    async fn a_revocation_made_again_ends_with_its_grant() {
        let port = crate::test_util::alloc_port();
        let dir = std::env::temp_dir().join(format!("grant-ends-{port}"));
        let mut cfg = crate::GossipConfig::default();
        cfg.bind_port = port;
        let mut tls = crate::TlsConfig::default();
        tls.auto_cert_dir = dir.clone();
        cfg.tls = Some(tls);
        let a = crate::GossipAgent::new(NodeId::new("127.0.0.1", port).unwrap(), cfg);
        a.start().await.unwrap();
        a.shutdown().await; // its own loop, on the clock that is not moved here
        let ctx = &a.task_ctx;
        let base = "grant/node:127.0.0.1:1/r1";
        let t0 = ctx.hlc.decision_now_ms();
        ctx.grant_decisions_spent.hold_revoked(base, t0 + 3_600_000, t0, t0);
        let (mut kept, mut seen) = (HashMap::new(), Seen::default());
        let mut stood = Vec::new();
        for minutes in [0u64, 55, 65, 110] {
            mycelium_core::sim_seam::step_wall_clock_for_test((minutes * 60_000) as i64);
            let _ = a.kv().delete(revocation_key(base));
            let _ = a.kv().delete(format!("{base}/checkpoint"));
            for later in [0, 1] {
                adopt(ctx, &mut seen);
                pass(ctx, &mut kept, 1_000_000 + minutes * 60_000 + later);
            }
            stood.push((ctx.grant_decisions_spent.revoked(ctx.hlc.decision_now_ms()).contains_key(base), stands_whole(ctx, base)));
        }
        mycelium_core::sim_seam::step_wall_clock_for_test(0);
        // Its genuine revocation, copied under more holders than are taken up.
        let ours = serde_json::to_vec(&sign(ctx, base, ctx.hlc.decision_now_ms()).unwrap()).unwrap();
        for i in 0..ADOPTED_AT_MOST + 50 {
            let _ = a.kv().set(format!("grant/node:10.0.0.1:{i}/r1/revoked"), ours.clone());
        }
        adopt(ctx, &mut seen);
        adopt(ctx, &mut seen);
        let taken_up = ctx.grant_decisions_spent.revoked(ctx.hlc.decision_now_ms()).len();
        let _ = std::fs::remove_dir_all(&dir);
        assert_eq!(stood, [(true, true), (true, true), (false, false), (false, false)]);
        assert_eq!(taken_up, ADOPTED_AT_MOST);
    }
}
