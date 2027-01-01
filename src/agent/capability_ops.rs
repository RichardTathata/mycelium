//! Capability / Requirement operations on `GossipAgent`.
//!
//! Phase 3 of the locality / topology / capabilities plan.
//!
//! - `advertise_capability` — write `cap/{node_id}/{ns}/{name}` and keep it
//!   gossiped for as long as the returned handle lives.
//! - `resolve` — snapshot filter-match over the local KV view of `cap/`.
//! - `watch_capabilities` — push-based stream of `Added` / `Removed` events.
//! - `declare_requirement` — write `req/{node_id}/{ns}/{name}` and spawn an
//!   auto-opacity watcher that writes `sys/load/{node_id}/req/{ns}/{name}`
//!   while the requirement is unsatisfied (composes with load-based opacity
//!   through the existing `is_self_opaque()` scanner).
//! - `watch_requirement` — push-based `RequirementStatus` view of one filter.
//! - `define_capability_group` + `watch_capability_group_definitions` —
//!   emergent group formation: any node whose own capabilities match the
//!   group's filter self-joins via `join_group`.

use crate::capability::{CapEntry, Capability, CapFilter};
use crate::node_id::NodeId;
use crate::signal::{LoadState, encode_load_state};
use bytes::Bytes;
use std::{
    sync::{Arc, atomic::{AtomicBool, Ordering}},
    time::Duration,
};
use tokio::sync::{watch, Notify};
use tracing::warn;

/// Shared registry for the consolidated opacity watcher spawned by
/// `declare_requirement`. Exactly one background task reads from this registry;
/// `declare_requirement` pushes entries and `notify`s the task, avoiding the
/// N-tasks-per-N-requirements scalability issue (C2 fix).
pub(crate) struct FilterOpacityRegistry {
    pub(crate) entries: std::sync::Mutex<Vec<RegEntry>>,
    pub(crate) notify:  Arc<Notify>,
    pub(super) spawned: AtomicBool,
}

pub(crate) struct RegEntry {
    pub(crate) opacity_key: Arc<str>,
    pub(crate) filter:      Arc<CapFilter>,
    pub(crate) cancelled:   Arc<AtomicBool>,
}

impl FilterOpacityRegistry {
    pub(crate) fn new() -> Self {
        Self {
            entries: std::sync::Mutex::new(Vec::new()),
            notify:  Arc::new(Notify::new()),
            spawned: AtomicBool::new(false),
        }
    }
}

use super::TaskCtx;

/// Sendable shutdown-await helper: yields once `shutdown_rx`'s value is `true`
/// (or its sender drops). Unlike `watch::Receiver::wait_for`, this returns
/// only `()` so no `Ref<'_, bool>` is held across the .await, which keeps
/// the surrounding `tokio::select!` future `Send`.
pub(super) async fn await_shutdown(rx: &mut watch::Receiver<bool>) {
    while !*rx.borrow() {
        if rx.changed().await.is_err() { return; }
    }
}

/// `tx.send(value)` raced against the node's shutdown, shutdown polled first: `false` when the node is shutting down
/// or the receiver is gone. A spawned task's un-raced send on a bounded channel whose reader has stopped reading parks
/// the task past the node's shutdown (#969's `watch_capabilities`; the housekeeping PR's siblings: the grants stream,
/// the log group stream, the schedule run stream's work, the A2A streamed send). A value not sent is dropped.
/// `watch_capabilities` keeps its own inline race (#969).
#[cfg_attr(not(feature = "gateway"), allow(dead_code))] // every caller is a gateway door
pub(super) async fn send_unless_shutdown<T>(
    tx:       &tokio::sync::mpsc::Sender<T>,
    value:    T,
    shutdown: &mut watch::Receiver<bool>,
) -> bool {
    tokio::select! { biased;
        _ = await_shutdown(shutdown) => false,
        r = tx.send(value)           => r.is_ok(),
    }
}

/// Idle window after the first prefix-watcher fire before a watcher runs its
/// reaction. Anti-entropy sync, partition heal, bulk-config push, and any
/// other burst of writes within this window are coalesced into one reaction
/// instead of N. 50 ms is a deliberate trade-off: small enough that single
/// writes still feel snappy (interactive operations stay sub-100 ms
/// end-to-end), large enough to cover typical kernel-level batching and
/// tokio scheduler granularity.
///
/// Used by every watcher that follows the "wait → reconcile" pattern:
/// `watch_capabilities`, `watch_requirement`, `watch_wiring`, `watch_demand`,
/// `watch_capability_group_definitions`, and a group's requirement watcher —
/// each through [`debounce_window`].
pub(super) const WATCHER_DEBOUNCE_MS: u64 = 50;

/// **The debounce window, through the timer seam** (#887). The window is a wait, and what follows it is a reconcile
/// that reads the clock, so where it ends among the node's other waits is part of the run a recording holds. Taken
/// on tokio's own timer it was not recorded: a replay on the paused clock ended it 50 ms after it began, always
/// ahead of the membership governor's 56 ms jitter begun just before, while a recording ended it on the wall — behind
/// the jitter whenever more than ~6 ms passed between the two starting (a slow CI runner) — and the replay diverged
/// at its first clock read (`recorded: membership/jitter`, `replayed: now_ms()`). Through the seam the recording
/// writes down when the window ended and the replay's arbiter takes the same turn.
///
/// One future per window, pinned by the caller across its drain loop: the window's end is fixed when it begins, as
/// the `sleep_until(deadline)` it replaces fixed it, and a fire inside the window does not restart it.
pub(super) fn debounce_window(stream: &'static str) -> impl std::future::Future<Output = ()> {
    mycelium_core::sim_seam::sleep_ms(stream, WATCHER_DEBOUNCE_MS)
}

/// Like `parse_cap_key` but emits a `warn!` on the unhappy path. Use at scan
/// sites where a malformed key is genuinely surprising (we only scan prefixes
/// whose entries are well-formed by convention).
/// Decode a `cap/` value into a [`CapEntry`], accepting the **older bare `Capability` encoding**.
///
/// An entry written by a node predating `CapEntry` carries no refresh interval, so one is assumed
/// (60 s — the advertise default). This fallback is the reason a reader must never decode a `cap/`
/// value with `CapEntry::decode` alone: a legacy entry would come back `None` and be **silently
/// skipped**, which reads as *that capability is not advertised* rather than *this reader is too
/// new to parse it*. Extracted 2026-09-24 after the P10 detector was written without it and
/// undercounted for exactly that reason.
pub(super) fn decode_cap_entry(bytes: &[u8]) -> Option<CapEntry> {
    CapEntry::decode(bytes)
        .or_else(|| Capability::decode(bytes).map(|cap| CapEntry { capability: cap, refresh_interval_ms: 60_000 }))
}

/// When an entry written at `written_ms` with `interval_ms` next changes freshness as `CapEntry::is_fresh` /
/// `ReqEntry::is_fresh` read it at `now_ms`: the first millisecond past its window if it is fresh, the first of its
/// window if it is stamped further ahead than the window, never if it is already stale (ER15, R10-07).
pub(super) fn freshness_change_ms(written_ms: u64, interval_ms: u64, now_ms: u64) -> Option<u64> {
    let window = 3u64.saturating_mul(interval_ms);
    if written_ms.saturating_sub(now_ms) > window {
        Some(written_ms - window)
    } else if now_ms.saturating_sub(written_ms) <= window {
        Some(written_ms.saturating_add(window).saturating_add(1))
    } else {
        None
    }
}

/// When an entry written at `written_ms` next crosses a filter's `max_age` as [`is_stale`] reads it at `now_ms`: the
/// first millisecond past it, or never once it is past (a stamp ahead of `now_ms` is not stale, and crosses later).
pub(super) fn max_age_change_ms(written_ms: u64, max_age_ms: u64, now_ms: u64) -> Option<u64> {
    (now_ms.saturating_sub(written_ms) <= max_age_ms).then(|| written_ms.saturating_add(max_age_ms).saturating_add(1))
}

/// The earliest wall instant at which an entry under `prefix` whose key passes `pick` changes freshness — the moment
/// a standing watch over those keys must look again, though nothing was written (ER15, R10-07). `cap/` and `gcap/`
/// values decode as [`CapEntry`] (legacy bare encodings included), `req/` as [`crate::capability::ReqEntry`]. When the
/// reader also drops an entry older than a filter's `max_age` ([`resolve_filter_at`]), pass it: that boundary counts
/// too (ER15, review round 1). One scan of the prefix, the same as the watch's own evaluation; `None` when no entry
/// will change.
pub(super) fn next_freshness_change_ms(
    kv_state: &crate::store::KvState,
    prefix:   &str,
    pick:     impl Fn(&str) -> bool,
    max_age:  Option<Duration>,
    now_ms:   u64,
) -> Option<u64> {
    use crate::capability::{CapFilter, ReqEntry};
    scan_prefix_kv_with_ts_unordered(kv_state, prefix)
        .into_iter()
        .filter(|(key, _, _)| pick(key))
        .filter_map(|(_, bytes, hlc_ts)| {
            let interval = if prefix.starts_with("req/") {
                ReqEntry::decode(&bytes).map(|e| e.refresh_interval_ms)
                    .or_else(|| CapFilter::decode(&bytes).map(|_| 60_000))?
            } else {
                decode_cap_entry(&bytes)?.refresh_interval_ms
            };
            let written = crate::hlc::physical_ms(hlc_ts);
            let window = freshness_change_ms(written, interval, now_ms);
            // A group projection's bound is widened to its own cadence, as `past_group_max_age` reads it.
            let bound = max_age.map(|ma| if prefix.starts_with("gcap/") { group_bound_ms(ma, interval) } else { duration_ms(ma) });
            let aged = bound.and_then(|ma| max_age_change_ms(written, ma, now_ms));
            window.into_iter().chain(aged).min()
        })
        .min()
}

/// How long a watch sleeps before looking again at `at`: never less than [`EXPIRY_WAKE_FLOOR_MS`], so a boundary read
/// on the wrong side of a millisecond cannot spin the loop, and never more than [`EXPIRY_WAKE_CEILING_MS`], so a far
/// stamp costs one wake a day rather than an unbounded timer.
pub(super) fn expiry_sleep_ms(at: u64, now_ms: u64) -> u64 {
    at.saturating_sub(now_ms).clamp(EXPIRY_WAKE_FLOOR_MS, EXPIRY_WAKE_CEILING_MS)
}

/// **Test-only:** a lag, in ms, a node's expiry-waking loops take after judging their view and before computing their
/// next wake, keyed by node id — a busy runtime's gap between the two, made certain (the flake of 2026-12-15).
#[cfg(test)]
pub(crate) static TEST_JUDGE_LAG_MS: std::sync::LazyLock<papaya::HashMap<String, u64>> =
    std::sync::LazyLock::new(papaya::HashMap::new);

/// Waits out [`TEST_JUDGE_LAG_MS`] for `node`; nothing outside a test build.
#[cfg(test)]
pub(super) async fn test_judge_lag(node: &NodeId) {
    let lag = TEST_JUDGE_LAG_MS.pin().get(&node.to_string()).copied();
    if let Some(ms) = lag { mycelium_core::sim_seam::sleep_ms("test/judge-lag", ms).await; }
}

/// **Test-only:** run once, by the next standing watch or group loop on `node` to take its initial snapshot, right after
/// it — a write landing between a watch's snapshot and its subscription, made certain (#1011's review, item 3).
#[cfg(test)]
#[allow(clippy::type_complexity)]
pub(crate) static TEST_AFTER_SNAPSHOT: std::sync::LazyLock<papaya::HashMap<String, Arc<dyn Fn() + Send + Sync>>> =
    std::sync::LazyLock::new(papaya::HashMap::new);

/// Runs and removes [`TEST_AFTER_SNAPSHOT`]'s hook for `node`; nothing outside a test build.
#[cfg(test)]
pub(super) fn test_after_snapshot(node: &NodeId) {
    let hook = TEST_AFTER_SNAPSHOT.pin().remove(&node.to_string()).cloned();
    if let Some(f) = hook { f(); }
}

/// The shortest sleep a watch takes before re-reading for an expiry.
pub(super) const EXPIRY_WAKE_FLOOR_MS: u64 = 10;
/// The longest; the watch recomputes on waking.
pub(super) const EXPIRY_WAKE_CEILING_MS: u64 = 24 * 60 * 60 * 1000;

pub(super) fn parse_cap_key_or_warn(prefix: &str, key: &str) -> Option<(NodeId, Arc<str>, Arc<str>)> {
    let parsed = parse_cap_key(prefix, key);
    if parsed.is_none() {
        warn!(prefix = %prefix, key = %key, "malformed key under capability/requirement prefix");
    }
    parsed
}

/// Returns `true` when `key` lives under the `cap/` prefix but is **not** a
/// bincode-encoded `Capability` — currently the only case is
/// `cap/{node}/locality/self`, which carries a `LocalityPath::encode` payload.
///
/// Every scanner of the `cap/` prefix must skip these keys before calling
/// `Capability::decode`. Without the skip, a multi-segment LocalityPath byte
/// stream can pattern-match enough of bincode's Capability layout that
/// `decode` reads a giant Vec length prefix and allocates terabytes of RAM
/// before failing.
pub(super) fn is_cap_locality_key(key: &str) -> bool {
    key.ends_with("/locality/self")
}

/// Splits `cap/{node_id}/{ns}/{name}` (or `req/...`) into its three components.
/// Returns `None` if the key has the wrong shape or contains too many segments.
fn parse_cap_key(prefix: &str, key: &str) -> Option<(NodeId, Arc<str>, Arc<str>)> {
    let rest = key.strip_prefix(prefix)?;
    let mut parts = rest.splitn(3, '/');
    let node_id_str = parts.next()?;
    let namespace   = parts.next()?;
    let name        = parts.next()?;
    if name.contains('/') { return None; }
    let node_id = node_id_str.parse::<NodeId>().ok()?;
    Some((node_id, Arc::from(namespace), Arc::from(name)))
}

// ── Free helpers (used by spawned tasks) ─────────────────────────────────────

/// Like `GossipAgent::scan_prefix`, but for a `KvState` reference held by a
/// spawned task that doesn't carry a `GossipAgent` handle.
pub(super) fn scan_prefix_kv(kv_state: &crate::store::KvState, prefix: &str) -> Vec<(Arc<str>, Bytes)> {
    scan_prefix_kv_with_ts(kv_state, prefix)
        .into_iter()
        .map(|(k, v, _ts)| (k, v))
        .collect()
}

/// Like `scan_prefix_kv`, but also returns each entry's HLC timestamp so
/// callers can apply `CapFilter::max_age` liveness checks.
pub(super) fn scan_prefix_kv_with_ts(kv_state: &crate::store::KvState, prefix: &str) -> Vec<(Arc<str>, Bytes, u64)> {
    // In key order, as `store::scan_kv_prefix` is (#700's review, finding 2): the store iterates in a per-process order.
    let mut out = scan_prefix_kv_with_ts_unordered(kv_state, prefix);
    out.sort_unstable_by(|a, b| a.0.cmp(&b.0));
    out
}

/// Every node's entries in `namespace` whose name `of` picks, as they stand in this node's view: fresh or not, by whom, the key,
/// and the stamp. For a reader that judges freshness itself.
pub(crate) fn entries_of(kv_state: &crate::store::KvState, namespace: &str, of: impl Fn(&str) -> bool) -> Vec<(NodeId, Arc<str>, Option<Capability>, u64)> {
    let store = kv_state.store.pin();
    let index = kv_state.prefix_index.pin();
    let Some(bucket) = index.get("cap") else { return Vec::new() };
    let bucket = bucket.pin();
    let entries = bucket.iter().filter(|(key, _)| key.rsplit_once('/').is_some_and(|(_, name)| of(name)));
    entries
        .filter_map(|(key, _)| {
            let (node, ns, n) = parse_cap_key("cap/", key)?;
            let entry = store.get(key.as_ref())?;
            let cap = decode_cap_entry(entry.data.as_ref()?).map(|e| e.capability);
            (*ns == *namespace && of(&n)).then_some((node, Arc::clone(key), cap, entry.timestamp))
        })
        .collect()
}

fn scan_prefix_kv_with_ts_unordered(kv_state: &crate::store::KvState, prefix: &str) -> Vec<(Arc<str>, Bytes, u64)> {
    let store_guard = kv_state.store.pin();
    let idx_guard   = kv_state.prefix_index.pin();
    // The bucket only for a prefix that names a whole first segment; a slash-less one scans the store (ER16).
    if let Some(bucket) = crate::store::indexed_segment(prefix).and_then(|seg| idx_guard.get(seg)) {
        bucket.pin().iter()
            .filter_map(|(key, _)| {
                if !key.starts_with(prefix) { return None; }
                let entry = store_guard.get(key.as_ref())?;
                let data  = entry.data.clone()?;
                Some((Arc::clone(key), data, entry.timestamp))
            })
            .collect()
    } else {
        store_guard.iter()
            .filter(|(k, v)| v.data.is_some() && k.starts_with(prefix))
            .map(|(k, v)| (Arc::clone(k), v.data.clone().expect("infallible: filtered by data.is_some() above"), v.timestamp))
            .collect()
    }
}

/// Scans `cap_ns_index` for entries matching `"{seg}/{ns}/{name}"` and returns
/// the corresponding store entries. O(k) where k is the number of nodes that
/// advertise this specific (seg, ns, name) combination — avoids a full bucket
/// scan when only one (ns, name) pair is queried.
pub(super) fn scan_cap_by_ns_name(
    kv_state: &crate::store::KvState,
    seg: &str,
    ns: &str,
    name: &str,
) -> Vec<(Arc<str>, Bytes, u64)> {
    let identity = format!("{seg}/{ns}/{name}");
    let store_guard = kv_state.store.pin();
    let idx_guard   = kv_state.cap_ns_index.pin();
    let Some(bucket) = idx_guard.get(identity.as_str()) else { return Vec::new() };
    let mut result: Vec<_> = bucket.pin().iter()
        .filter_map(|(key, _)| {
            let entry = store_guard.get(key.as_ref())?;
            let data  = entry.data.clone()?;
            Some((Arc::clone(key), data, entry.timestamp))
        })
        .collect();
    result.sort_unstable_by(|a, b| a.0.cmp(&b.0));
    result
}

/// Returns current wall-clock milliseconds for max_age comparisons — [`now_ms`], which was a
/// second copy of it in this file until post-360 row J (2026-10-12).
#[inline]
fn age_now_ms() -> u64 {
    now_ms()
}

/// A duration in whole milliseconds, saturating at `u64::MAX` rather than truncating (`as u64` on `as_millis()` wraps
/// a duration past 584 million years to a small number, which made a huge `max_age` reject everything; ER35 review).
#[inline]
pub(super) fn duration_ms(d: Duration) -> u64 {
    u64::try_from(d.as_millis()).unwrap_or(u64::MAX)
}

/// True if the capability entry is older than `max_age` based on its HLC timestamp.
#[inline]
fn is_stale(hlc_ts: u64, now_ms: u64, max_age: std::time::Duration) -> bool {
    stale_ms(hlc_ts, now_ms, duration_ms(max_age))
}

#[inline]
fn stale_ms(hlc_ts: u64, now_ms: u64, bound_ms: u64) -> bool {
    now_ms.saturating_sub(crate::hlc::physical_ms(hlc_ts)) > bound_ms
}

/// The bound a group projection (`gcap/`) is judged by: the caller's `max_age`, but never less than twice the
/// projection's own refresh interval. The library sets that cadence (`GCAP_REASSERT_INTERVAL`, 60 s), not the
/// advertiser the caller configured, so a projection's age inside it says nothing about whether the member is healthy
/// — rejecting it for where it sits in that cycle would be phase noise, not a judgement on the promise. Twice, to
/// tolerate gossip delay and one late tick (ER35 review round 1). `cap/` stays strict: its interval is the caller's to
/// match by the documented 4–6× guidance.
#[inline]
pub(super) fn group_bound_ms(max_age: Duration, refresh_interval_ms: u64) -> u64 {
    duration_ms(max_age).max(refresh_interval_ms.saturating_mul(2))
}

/// Is an advertisement stamped `hlc_ts` past the caller's `filter.max_age` at `now_ms`? The one rule every local
/// entry point that takes a filter reads — `resolve`, wiring, a wired dispatch, demand, the standing watches (decision
/// D12: the bound is the caller's, at every local entry point, and never gossiped; ER35, R10-04). `false` without a
/// bound. A standing watch wakes at its boundary through [`next_freshness_change_ms`]'s `max_age`.
#[inline]
pub(super) fn past_max_age(filter: &CapFilter, hlc_ts: u64, now_ms: u64) -> bool {
    filter.max_age.is_some_and(|max_age| is_stale(hlc_ts, now_ms, max_age))
}

/// [`past_max_age`] for a group projection (`gcap/`) refreshed every `refresh_interval_ms`: judged against
/// [`group_bound_ms`], the caller's `max_age` widened to twice the projection's own cadence.
#[inline]
pub(super) fn past_group_max_age(filter: &CapFilter, hlc_ts: u64, refresh_interval_ms: u64, now_ms: u64) -> bool {
    filter.max_age.is_some_and(|max_age| stale_ms(hlc_ts, now_ms, group_bound_ms(max_age, refresh_interval_ms)))
}

/// **Test helper: wait until this node's own advertisement of `ns/name` resolves**, as the gateway's lookup reads it
/// (`resolve_cap_providers`, the line `/gateway/llm/call` and `/gateway/llm/stream` answer `404 no_provider` on).
/// `advertise_capability` hands the first write to a spawned task, so a capability is not resolvable when it returns
/// — a test that calls a door at once can find no provider. Polls with a deadline; panics naming the capability.
/// Gated on the features its callers need — the LLM doors (`llm`), and `/a2a` and the provider's admission of a skill
/// (`compliance`; every `/a2a` caller is gated on it too): a build without either has no caller (the feature-gated
/// dead-code trap — `--features a2a` alone is one).
#[cfg(all(test, any(feature = "llm", feature = "compliance")))]
pub(crate) async fn until_advertised(ctx: &super::TaskCtx, ns: &str, name: &str) {
    let filter = CapFilter::new(ns, name);
    let deadline = std::time::Instant::now() + std::time::Duration::from_secs(20);
    while !resolve_filter_against_kv(ctx, &filter, Door::Background).iter().any(|(node, _)| node == &ctx.node_id) {
        assert!(std::time::Instant::now() < deadline, "{ns}/{name} was never advertised by this node (20 s)");
        tokio::time::sleep(std::time::Duration::from_millis(10)).await;
    }
}

/// Snapshot resolve from this node's view, for callers that hold the task context (spawned tasks, the gateway,
/// `/a2a`): [`resolve_filter_at`] now, then the capability-authorization gate ([`AuthzRead`]) (ER35 PR B).
pub(super) fn resolve_filter_against_kv(
    ctx:    &TaskCtx,
    filter: &CapFilter,
    door:   Door,
) -> Vec<(NodeId, Capability)> {
    resolve_filter_admitted_at(ctx, filter, age_now_ms(), door)
}

/// [`resolve_filter_at`] at a `now_ms` the caller read, each advertiser then admitted by the capability-authorization
/// gate — for a pass that reads the clock once (the membership governor, the coverage-gap detector).
pub(super) fn resolve_filter_admitted_at(ctx: &TaskCtx, filter: &CapFilter, now_ms: u64, door: Door) -> Vec<(NodeId, Capability)> {
    resolve_filter_in(&AuthzRead::new(ctx, door), filter, now_ms)
}

/// [`resolve_filter_at`] through a read the caller holds across several filters — so a loop over members or
/// requirements counts each refused advertiser once (`suggest_leader_with_requirements`, the state machine's Planning
/// gate; round 2 of #971's review, R2-4).
pub(super) fn resolve_filter_in(read: &AuthzRead<'_>, filter: &CapFilter, now_ms: u64) -> Vec<(NodeId, Capability)> {
    let mut out = resolve_filter_at(&read.ctx.kv_state, filter, now_ms);
    out.retain(|(node, cap)| read.admits(node, cap));
    out
}

/// Who is asking, for the capability-authorization gate's accounting (ER35 PR B, round 2 of #971's review, B2). A
/// **caller-facing** read — `resolve`, `resolve_wiring`, a wired dispatch, the gateway's lookups, `/a2a`'s task
/// routing, sharding, `demand`, `GET /gateway/demand`, `suggest_leader_with_requirements` and the state machine's
/// Planning gate (`Idle → Planning`'s `required_capabilities`, one read per transition;
/// `the_planning_gate_is_a_caller_facing_door`) — counts what it refused and
/// warns (rate-limited); a **background** re-evaluation (the watches, opacity, the group `requires` loop, the
/// governor, the coverage-gap detector, the agent card's skill list) applies the same rule silently, so a forged
/// advertiser cannot amplify the log or the counter.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) enum Door {
    Caller,
    Background,
}

/// **The capability-authorization gate every resolver door reads** (WS-D / M6, D4–D5; ER35 PR B): one read's view of
/// the `sys/capauthz/{ns}/{name}` policies. An advertiser is admitted unless a policy governs its capability and its
/// signature-verified role claim holds none of the required roles.
///
/// **Only a signed policy reaches the widened doors** (round 2, B1): a policy signed under a key this node trusts for
/// its signer ([`super::capauthz::PolicyRead::Verified`]) applies at every door — wiring and wired dispatch, demand,
/// the gateway's lookups, `/a2a`, sharding, the requirement paths, the watches, the membership governor (peers and
/// this node itself) and the coverage-gap detector. A legacy unsigned policy, or one that does not verify, applies at
/// `resolve` / `resolve_for_caller` only ([`AuthzRead::resolve_reach`]) — what it decided before — and is counted on
/// `cap_authz_unsigned_policies` at a caller-facing door. No policy, or a build without `compliance`: admitted.
///
/// Accounting ([`Door`]): a caller-facing read counts each refused advertiser once (`cap_authz_violations`) and each
/// unverified policy it met once (`cap_authz_unsigned_policies`) when it ends, and warns at most once per 10 s per
/// process; a background read counts nothing. Policies are read once per read.
pub(super) struct AuthzRead<'a> {
    ctx:        &'a TaskCtx,
    #[cfg_attr(not(feature = "compliance"), allow(dead_code))]
    door:       Door,
    #[cfg_attr(not(feature = "compliance"), allow(dead_code))]
    any_policy: bool,
    #[cfg(feature = "compliance")]
    tally:      std::cell::RefCell<AuthzTally>,
}

#[cfg(feature = "compliance")]
#[derive(Default)]
struct AuthzTally {
    policies:   ahash::AHashMap<(Arc<str>, Arc<str>), super::capauthz::PolicyRead>,
    refused:    ahash::AHashSet<NodeId>,
    unverified: ahash::AHashSet<(Arc<str>, Arc<str>)>,
}

impl<'a> AuthzRead<'a> {
    /// A read at `door`, applying signed policies only.
    pub(super) fn new(ctx: &'a TaskCtx, door: Door) -> Self {
        Self { ctx, door, any_policy: false, #[cfg(feature = "compliance")] tally: Default::default() }
    }

    /// `resolve`'s reach: any policy, verified or not — what an unverified policy has decided since D4, kept so no
    /// upgrade step weakens what is enforced today. `resolve` / `resolve_for_caller` read it at [`Door::Caller`];
    /// `watch_capabilities`' re-read at [`Door::Background`], so it matches its first snapshot (R2-3) silently.
    pub(super) fn resolve_reach(ctx: &'a TaskCtx, door: Door) -> Self {
        Self { ctx, door, any_policy: true, #[cfg(feature = "compliance")] tally: Default::default() }
    }

    /// Is `advertiser` admitted to provide `cap` in this read?
    pub(super) fn admits(&self, advertiser: &NodeId, cap: &Capability) -> bool {
        #[cfg(feature = "compliance")]
        {
            use super::capauthz::PolicyRead;
            let key = (Arc::clone(&cap.namespace), Arc::clone(&cap.name));
            let policy = {
                let mut t = self.tally.borrow_mut();
                t.policies.entry(key.clone())
                    .or_insert_with(|| super::capauthz::read_policy(self.ctx, &cap.namespace, &cap.name))
                    .clone()
            };
            let required = match policy {
                PolicyRead::Open => return true,
                PolicyRead::Verified(r) => r,
                PolicyRead::Unverified(r) => {
                    self.tally.borrow_mut().unverified.insert(key);
                    if !self.any_policy { return true; }
                    r
                }
            };
            if super::capauthz::advertiser_authorized(self.ctx, advertiser, &required) {
                return true;
            }
            self.tally.borrow_mut().refused.insert(advertiser.clone());
            false
        }
        #[cfg(not(feature = "compliance"))]
        {
            let _ = (advertiser, cap);
            true
        }
    }
}

#[cfg(feature = "compliance")]
impl Drop for AuthzRead<'_> {
    fn drop(&mut self) {
        if self.door != Door::Caller { return; }
        let t = self.tally.borrow();
        let (refused, unverified) = (t.refused.len() as u64, t.unverified.len() as u64);
        if refused == 0 && unverified == 0 { return; }
        use std::sync::atomic::Ordering::Relaxed;
        self.ctx.cap_authz_violations.fetch_add(refused, Relaxed);
        self.ctx.cap_authz_unsigned_policies.fetch_add(unverified, Relaxed);
        // At most one warning per 10 s per process: a forged advertiser or policy cannot flood the log.
        static LAST_WARN_MS: std::sync::atomic::AtomicU64 = std::sync::atomic::AtomicU64::new(0);
        let now = mycelium_core::sim_seam::wall_now_ms();
        let last = LAST_WARN_MS.load(Relaxed);
        if now.saturating_sub(last) >= 10_000 && LAST_WARN_MS.compare_exchange(last, now, Relaxed, Relaxed).is_ok() {
            let refused_nodes: Vec<String> = t.refused.iter().map(|n| n.to_string()).collect();
            let unverified_caps: Vec<String> = t.unverified.iter().map(|(ns, n)| format!("{ns}/{n}")).collect();
            warn!(refused = ?refused_nodes, unverified_policies = ?unverified_caps,
                "capauthz: routed around advertisers lacking a required role; an unsigned or unverified policy applies \
                 at resolve only (re-issue it with set_capability_authz) — further warnings for 10 s suppressed");
        }
    }
}


/// Of `of`, those whose node may provide `ns/name` by the policy of that name, as `resolve` judges it. For a reader of advertisements whose own
/// names no policy can give, as a companion's store has: it asks for a name that stays.
pub(crate) fn who_may_provide<T>(ctx: &TaskCtx, ns: &str, name: &str, caller: bool, mut of: Vec<T>, node: impl Fn(&T) -> &NodeId) -> Vec<T> {
    let (read, asked) = (AuthzRead::resolve_reach(ctx, if caller { Door::Caller } else { Door::Background }), Capability::new(ns, name));
    of.retain(|t| read.admits(node(t), &asked));
    of
}

/// Some policy stands for `ns/name`.
pub(crate) fn has_policy(ctx: &TaskCtx, ns: &str, name: &str) -> bool {
    #[cfg(feature = "compliance")]
    return super::capauthz::read_policy(ctx, ns, name) != super::capauthz::PolicyRead::Open;
    #[cfg(not(feature = "compliance"))]
    {
        let _ = (ctx, ns, name);
        false
    }
}

/// [`resolve_filter_against_kv`] at a `now_ms` the caller read: a pass that resolves several filters reads the
/// clock once, so a recording holds one wall read per pass rather than one per filter.
pub(super) fn resolve_filter_at(
    kv_state: &crate::store::KvState,
    filter:   &CapFilter,
    now_ms:   u64,
) -> Vec<(NodeId, Capability)> {
    let mut out = Vec::new();
    for (key, bytes, hlc_ts) in scan_prefix_kv_with_ts(kv_state, "cap/") {
        if is_cap_locality_key(&key) { continue; }
        let Some((node_id, _ns, _name)) = parse_cap_key_or_warn("cap/", &key) else { continue };
        let Some(entry) = decode_cap_entry(&bytes)
        else {
            warn!(key = %key, "malformed Capability — peer sent bytes that did not decode");
            continue;
        };
        if !entry.is_fresh(hlc_ts, now_ms) { continue; }
        if past_max_age(filter, hlc_ts, now_ms) { continue; }
        let cap = entry.capability;
        if filter.matches(&cap) {
            out.push((node_id, cap));
        }
    }
    out
}

/// Every *fresh* `cap/` advertisement in this view, with the node, namespace and name its key names:
/// the locality entry skipped, a legacy bare `Capability` read through [`decode_cap_entry`], and an
/// entry older than three refresh intervals left out (`CapEntry::is_fresh`) — a crashed provider's ad
/// is never tombstoned, so this is where it evaporates (rule `kv.expiry`). For a reader that needs
/// the key's segments rather than a filter; [`resolve_filter_against_kv`] is the filtered one.
#[cfg(feature = "a2a")] // its reader: the A2A card
pub(super) fn scan_fresh_caps(kv_state: &crate::store::KvState) -> Vec<(NodeId, Arc<str>, Arc<str>, Capability)> {
    let now_ms = age_now_ms();
    let mut out = Vec::new();
    for (key, bytes, hlc_ts) in scan_prefix_kv_with_ts(kv_state, "cap/") {
        if is_cap_locality_key(&key) { continue; }
        let Some((node_id, ns, name)) = parse_cap_key_or_warn("cap/", &key) else { continue };
        let Some(entry) = decode_cap_entry(&bytes) else {
            warn!(key = %key, "malformed Capability — peer sent bytes that did not decode");
            continue;
        };
        if entry.is_fresh(hlc_ts, now_ms) {
            out.push((node_id, ns, name, entry.capability));
        }
    }
    out
}

/// Whether this node's **own** entry has not aged out: written no more than three refresh intervals ago. A
/// node reading its own advertisement judges staleness only, not a stamp ahead of its wall clock — its HLC can
/// run ahead (a peer ahead within the drift bound, the wall clock stepped back), and the symmetric
/// `CapEntry::is_fresh` would then quarantine its own skill (#734's review, finding 5). An entry it stopped
/// refreshing — read back from persisted state after a restart — has aged out.
fn own_entry_live(entry: &CapEntry, hlc_ts: u64, now_ms: u64) -> bool {
    now_ms.saturating_sub(crate::hlc::physical_ms(hlc_ts)) <= 3u64.saturating_mul(entry.refresh_interval_ms)
}

/// This node's own capabilities that have not aged out ([`own_entry_live`]) — the one reading of a node's own
/// entries: the group projection, the governor's own eligibility, `CapabilitiesHandle::own_advertised` (agent facts).
/// The clock is read only when there is an entry to judge, so a node advertising nothing adds no read to a recording.
pub(super) fn own_live_caps(kv_state: &crate::store::KvState, own: &NodeId) -> Vec<Capability> {
    own_live_caps_with(kv_state, own, None)
}

/// [`own_live_caps`] at a `now_ms` the caller already read (one read per governor pass).
pub(super) fn own_live_caps_at(kv_state: &crate::store::KvState, own: &NodeId, now_ms: u64) -> Vec<Capability> {
    own_live_caps_with(kv_state, own, Some(now_ms))
}

fn own_live_caps_with(kv_state: &crate::store::KvState, own: &NodeId, mut now_ms: Option<u64>) -> Vec<Capability> {
    let mut out = Vec::new();
    for (key, bytes, hlc_ts) in scan_prefix_kv_with_ts(kv_state, &format!("cap/{own}/")) {
        if is_cap_locality_key(&key) { continue; }
        match decode_cap_entry(&bytes) {
            Some(entry) if own_entry_live(&entry, hlc_ts, *now_ms.get_or_insert_with(age_now_ms)) => out.push(entry.capability),
            Some(_) => {}
            None => warn!(key = %key, "malformed own Capability — local cap/ entry did not decode"),
        }
    }
    out
}

/// How long after `now_ms` the first of this node's own live entries ages out ([`own_entry_live`]): the moment a
/// watcher that reads them must look again though nothing was written (ER9-F2: the group projection). `None` when
/// none is live. Read at the caller's `now_ms`, so it adds no wall read.
pub(super) fn own_caps_age_out_in_ms(kv_state: &crate::store::KvState, own: &NodeId, now_ms: u64) -> Option<u64> {
    scan_prefix_kv_with_ts_unordered(kv_state, &format!("cap/{own}/"))
        .into_iter()
        .filter(|(key, _, _)| !is_cap_locality_key(key))
        .filter_map(|(_, bytes, hlc_ts)| {
            let entry = decode_cap_entry(&bytes)?;
            own_entry_live(&entry, hlc_ts, now_ms).then(|| {
                crate::hlc::physical_ms(hlc_ts)
                    .saturating_add(3u64.saturating_mul(entry.refresh_interval_ms))
                    .saturating_add(1)
                    .saturating_sub(now_ms)
            })
        })
        .min()
}

/// Does this node advertise `ns/name`, not aged out? One read of `cap/{own}/{ns}/{name}` — the provider
/// preflight's check, per `skill.invoke`, so it scans nothing else and warns about no peer's entry.
#[cfg(all(feature = "gateway", feature = "tls"))]
pub(super) fn own_cap_live(kv_state: &crate::store::KvState, own: &NodeId, ns: &str, name: &str) -> bool {
    let key = format!("cap/{own}/{ns}/{name}");
    let store = kv_state.store.pin();
    let Some(stored) = store.get(key.as_str()) else { return false };
    let Some(bytes) = stored.data.as_ref() else { return false };
    decode_cap_entry(bytes).is_some_and(|entry| own_entry_live(&entry, stored.timestamp, age_now_ms()))
}

// (wiring_snapshot, locality helpers, and gcap key parsing live in
// `super::wiring`.) Below: helpers that remain co-located with their
// callers in this module.


/// Aggregates `sys/load/{node}/*` fill ratios for ranking in
/// `suggest_leader_with_requirements`.
pub(super) fn aggregate_fill(kv_state: &crate::store::KvState, node: &NodeId) -> f32 {
    let prefix = format!("sys/load/{}/", node);
    let mut total = 0.0_f32;
    for (_, bytes) in scan_prefix_kv(kv_state, &prefix) {
        if let Some(state) = crate::signal::decode_load_state(&bytes) {
            total += state.fill_ratio;
        }
    }
    total
}

/// Free-function flavour of `GossipAgent::subscribe_prefix` for callers that
/// only hold a `&KvState`. Lazy-creates the prefix watcher entry if absent. One implementation with
/// the core's ([`subscribe_prefix_watch`](mycelium_core::store::subscribe_prefix_watch)); this was its twin.
pub(crate) fn subscribe_prefix_on_kv(
    kv_state: &crate::store::KvState,
    prefix:   Arc<str>,
) -> watch::Receiver<u64> {
    mycelium_core::store::subscribe_prefix_watch(kv_state, prefix)
}

/// Background task for the Phase-3 `declare_requirement` opacity coupling.
/// Writes `LoadState { is_opaque: true }` to `opacity_key` in the local KV
/// store and fans it out over gossip.
fn write_opacity_key(ctx: &TaskCtx, opacity_key: &Arc<str>) {
    use crate::framing::{dispatch_gossip_try_send, ForwardHint, make_gossip_update};
    use crate::store::apply_and_notify;
    let payload = encode_load_state(&LoadState {
        fill_ratio: 1.0, is_opaque: true, written_at_ms: now_ms(),
    });
    // Through the soft-state gate: closed by shutdown before its sweep (#627's review).
    ctx.soft_state_gate.write(|| {
        let upd = make_gossip_update(
            &ctx.node_id, ctx.default_ttl, Arc::clone(opacity_key), payload, false, &ctx.hlc,
        );
        apply_and_notify(&ctx.kv_state, &upd);
        mycelium_core::ops::count_local_write(false);
        dispatch_gossip_try_send(
            &ctx.gossip_txs, crate::framing::local_kv_wire_msg(ctx, upd),
            ctx.node_id.id_hash(), ForwardHint::All, &ctx.kv_state.dropped_frames,
        );
    });
}

/// Tombstones `opacity_key` in the local KV store and fans the tombstone over
/// gossip. Used by the consolidated watcher when a requirement becomes
/// satisfied or is retracted.
fn clear_opacity_key(ctx: &TaskCtx, opacity_key: &Arc<str>) {
    use crate::framing::{dispatch_gossip_try_send, ForwardHint, make_gossip_update};
    use crate::store::apply_and_notify;
    let upd = make_gossip_update(
        &ctx.node_id, ctx.default_ttl, Arc::clone(opacity_key), Bytes::new(), true, &ctx.hlc,
    );
    apply_and_notify(&ctx.kv_state, &upd);
    mycelium_core::ops::count_local_write(true);
    dispatch_gossip_try_send(
        &ctx.gossip_txs, crate::framing::local_kv_wire_msg(ctx, upd),
        ctx.node_id.id_hash(), ForwardHint::All, &ctx.kv_state.dropped_frames,
    );
}

/// Single background task that manages opacity for all declared requirements
/// (C2 fix: replaces N per-requirement `run_filter_opacity_watcher` tasks with
/// one task and one `cap/` subscription).
///
/// Wakes on any `cap/` change or on a `registry.notify` signal (fired when a
/// requirement is added or retracted). On each wake, merges new entries from
/// the registry into its local tracking list, then scans all live entries and
/// updates opacity accordingly. Cancelled entries are cleaned up immediately.
///
/// Phase-7 group-req opacity is handled inline by C3's
/// `run_group_membership_task`, which co-locates it with the `gcap/`
/// reassertion loop.
pub(super) async fn run_consolidated_opacity_watcher(
    ctx:             Arc<TaskCtx>,
    mut shutdown_rx: watch::Receiver<bool>,
    registry:        Arc<FilterOpacityRegistry>,
) {
    struct LocalEntry {
        opacity_key:    Arc<str>,
        filter:         Arc<CapFilter>,
        cancelled:      Arc<AtomicBool>,
        opaque_written: bool,
    }

    let mut local: Vec<LocalEntry> = Vec::new();
    let mut cap_rx = subscribe_prefix_on_kv(&ctx.kv_state, Arc::<str>::from("cap/"));
    // The watcher's own marks (F1's review): a change to one — the start-time clear of replayed marks, a peer's
    // stale copy repaired back by anti-entropy — wakes the scan below, which reconciles it.
    let mut own_rx = subscribe_prefix_on_kv(&ctx.kv_state, Arc::<str>::from(format!("{}{}/req/", crate::signal::kv_ns::LOAD, ctx.node_id).as_str()));

    // Track, for each opacity key, its **newest live registration** — the one whose filter the `req/` record
    // carries (ER10; review round 1: the merge used to skip a key already tracked, and the first pass did not
    // dedupe, so two filters of one name were judged by the oldest while the record carried the newest). A cancelled
    // registration is kept in the registry only while it is the one tracked here, for the scan below to clear or
    // hand over; any other is dropped, so none lingers.
    fn adopt_newest(ctx: &TaskCtx, registry: &FilterOpacityRegistry, local: &mut Vec<LocalEntry>) {
        let newest: Vec<(Arc<str>, Arc<CapFilter>, Arc<AtomicBool>)> = {
            let mut entries = registry.entries.lock().unwrap_or_else(|e| e.into_inner());
            entries.retain(|e| !e.cancelled.load(Ordering::Acquire) || local.iter().any(|l| Arc::ptr_eq(&l.cancelled, &e.cancelled)));
            let mut newest: Vec<(Arc<str>, Arc<CapFilter>, Arc<AtomicBool>)> = Vec::new();
            for e in entries.iter().rev() {
                if e.cancelled.load(Ordering::Acquire) || newest.iter().any(|(k, _, _)| *k == e.opacity_key) {
                    continue;
                }
                newest.push((Arc::clone(&e.opacity_key), Arc::clone(&e.filter), Arc::clone(&e.cancelled)));
            }
            newest
        };
        for (opacity_key, filter, cancelled) in newest {
            match local.iter_mut().find(|l| l.opacity_key == opacity_key) {
                // The scan re-judges the key under the newest filter, writing or clearing it.
                Some(l) => if !Arc::ptr_eq(&l.cancelled, &cancelled) {
                    l.filter = filter;
                    l.cancelled = cancelled;
                },
                None => {
                    let satisfied = !resolve_filter_against_kv(ctx, &filter, Door::Background).is_empty();
                    if !satisfied {
                        write_opacity_key(ctx, &opacity_key);
                    }
                    local.push(LocalEntry { opacity_key, filter, cancelled, opaque_written: !satisfied });
                }
            }
        }
    }

    // Initial pass: pick up any entries registered before the task started. The wake is computed from the instant read
    // before the pass judges satisfaction, never a later one (`watch_capabilities`' `judged_at`).
    let initial_judged = now_ms();
    adopt_newest(&ctx, &registry, &mut local);

    // Satisfaction is judged at read (`kv.expiry`), so the loop also wakes when the next `cap/` advertisement of a
    // tracked name changes freshness — a requirement whose last provider goes quiet turns opaque once its window
    // passes, with nothing written (ER15's sibling).
    // Each tracked filter's own `max_age` counts (review round 1), so one scan per tracked name — the cost the
    // satisfaction pass already pays.
    let next_change = |local: &[LocalEntry], now: u64| {
        local.iter().filter_map(|l| {
            let needle = format!("/{}/{}", l.filter.namespace, l.filter.name);
            next_freshness_change_ms(&ctx.kv_state, "cap/", |k| k.ends_with(needle.as_str()), l.filter.max_age, now)
        }).min()
    };
    #[cfg(test)] test_judge_lag(&ctx.node_id).await; // the initial judgement's lag too
    let mut wake_at = next_change(&local, initial_judged);
    loop {
        let sleep = wake_at.map(|at| expiry_sleep_ms(at, now_ms()));
        tokio::select! { biased;
            _ = await_shutdown(&mut shutdown_rx)  => break,
            _ = registry.notify.notified()        => {},
            r = cap_rx.changed() => { if r.is_err() { break; } }
            r = own_rx.changed() => { if r.is_err() { break; } }
            _ = mycelium_core::sim_seam::sleep_ms("requirement/opacity-expiry", sleep.unwrap_or(0)), if sleep.is_some() => {}
        }

        // Read before the pass judges satisfaction; the next wake is computed from it, as `initial_judged` is.
        let judged_at = now_ms();
        // Merge entries added since last wake.
        adopt_newest(&ctx, &registry, &mut local);

        // Scan all live entries; remove cancelled ones after clearing their key.
        let mut i = 0;
        while i < local.len() {
            if local[i].cancelled.load(Ordering::Acquire) {
                // Two requirements of one name share one opacity key (ER10): drop only the cancelled registrations
                // of it, and while another of the name is live, track that one under the same key instead of
                // clearing it. Until ER10 this removed every registration of the key, so dropping one of two
                // requirements of a model stopped the other's opacity being tracked at all.
                let successor = {
                    let mut entries = registry.entries.lock().unwrap_or_else(|e| e.into_inner());
                    entries.retain(|e| !(e.opacity_key == local[i].opacity_key && e.cancelled.load(Ordering::Acquire)));
                    entries.iter().rev().find(|e| e.opacity_key == local[i].opacity_key)
                        .map(|e| (Arc::clone(&e.filter), Arc::clone(&e.cancelled)))
                };
                if let Some((filter, cancelled)) = successor {
                    local[i].filter = filter;
                    local[i].cancelled = cancelled;
                    continue;
                }
                if local[i].opaque_written {
                    clear_opacity_key(&ctx, &local[i].opacity_key);
                }
                local.swap_remove(i);
                continue;
            }
            // Reconcile, not only transitions (F1's review): the mark states what this node observes now. A mark the
            // requirement wants and the store does not hold live — the start-time clear removed it, or it was never
            // written — is written; one it does not want and the store holds — a peer's stale copy repaired back — is
            // cleared. Read fresh on every pass; a change after the read wakes the next pass (`own_rx`).
            let want = resolve_filter_against_kv(&ctx, &local[i].filter, Door::Background).is_empty();
            let live = ctx.kv_state.store.pin().get(local[i].opacity_key.as_ref()).is_some_and(|e| e.data.is_some());
            match (want, live) {
                (true, false) => write_opacity_key(&ctx, &local[i].opacity_key),
                (false, true) => clear_opacity_key(&ctx, &local[i].opacity_key),
                _ => {}
            }
            local[i].opaque_written = want;
            i += 1;
        }
        #[cfg(test)] test_judge_lag(&ctx.node_id).await;
        wake_at = next_change(&local, judged_at);
    }

    // Shutdown: clear all remaining opacity keys so KV is left clean.
    for entry in &local {
        if entry.opaque_written {
            clear_opacity_key(&ctx, &entry.opacity_key);
        }
    }
}

/// Unix-ms now, through the replay seam — the one wall clock every `now_ms` copy reads
/// ([`mycelium_core::sim_seam::wall_now_ms`]; saturates to 0 before the epoch). Until post-360
/// row J (2026-10-12) this and `intent::now_ms` read `SystemTime::now()` directly, so under `sim`
/// a recording could not replay the freshness decisions that depend on them.
pub(super) fn now_ms() -> u64 {
    mycelium_core::sim_seam::wall_now_ms()
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Every `now_ms` is the seam's clock (post-360 row J): the agent's two copies and the
    /// federation edge's agree with `sim_seam::wall_now_ms` to the millisecond scale, and read
    /// Unix milliseconds, not seconds or nanoseconds. The structural half of the pin is the
    /// sim-seam gate's baseline: a direct `SystemTime::now()` reappearing in either file is `+1`.
    #[test]
    fn every_now_ms_is_the_seams_wall_clock() {
        let seam_before = mycelium_core::sim_seam::wall_now_ms();
        let a = now_ms();
        let mut reads = vec![("capability_ops", a), ("intent", crate::agent::intent::now_ms())];
        #[cfg(feature = "tls")]
        reads.push(("federation::edge", crate::federation::edge::now_ms()));
        let seam_after = mycelium_core::sim_seam::wall_now_ms();
        for (name, v) in reads {
            assert!(
                (seam_before..=seam_after).contains(&v),
                "{name}::now_ms() = {v} is not between two seam reads {seam_before}..={seam_after}"
            );
        }
        // 2020-01-01T00:00:00Z in ms: a seconds or nanoseconds clock fails here.
        assert!(a > 1_577_836_800_000, "not Unix milliseconds: {a}");
        assert!(a < 1_577_836_800_000 * 1_000, "not Unix milliseconds: {a}");
    }

    /// `write_opacity_key` goes through the soft-state gate: once shutdown has closed it, a requirement
    /// going unmet writes nothing that could overtake the sweep's tombstone (#628's review, finding 2 —
    /// the gated sites other than `run_kv_persist_task` had no test).
    #[test]
    fn write_opacity_key_writes_nothing_once_the_gate_is_closed() {
        let port = crate::test_util::alloc_port();
        let agent = crate::GossipAgent::new(crate::NodeId::new("127.0.0.1", port).unwrap(), crate::GossipConfig::default());
        let ctx = &agent.task_ctx;
        let open_key: Arc<str> = Arc::from(format!("sys/load/{}/req/t/open", ctx.node_id).as_str());
        write_opacity_key(ctx, &open_key);
        assert!(ctx.kv_state.store.pin().get(&open_key).is_some_and(|e| e.data.is_some()), "an open gate writes");
        ctx.soft_state_gate.close();
        let closed_key: Arc<str> = Arc::from(format!("sys/load/{}/req/t/closed", ctx.node_id).as_str());
        write_opacity_key(ctx, &closed_key);
        assert!(ctx.kv_state.store.pin().get(&closed_key).is_none(), "a closed gate writes nothing");
    }

    #[test]
    fn parse_cap_key_extracts_components() {
        let key = "cap/127.0.0.1:8080/compute/gpu";
        let (node_id, ns, name) = parse_cap_key("cap/", key).expect("parse");
        assert_eq!(node_id.to_string(), "127.0.0.1:8080");
        assert_eq!(ns.as_ref(),  "compute");
        assert_eq!(name.as_ref(), "gpu");
    }

    #[test]
    fn parse_cap_key_rejects_extra_segments() {
        let key = "cap/127.0.0.1:8080/compute/gpu/extra";
        assert!(parse_cap_key("cap/", key).is_none());
    }

    #[test]
    fn parse_cap_key_rejects_bad_node_id() {
        let key = "cap/not-a-socket/compute/gpu";
        assert!(parse_cap_key("cap/", key).is_none());
    }

}
