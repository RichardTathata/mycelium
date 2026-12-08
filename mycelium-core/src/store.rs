use crate::framing::GossipUpdate;
use crate::locality::LocalityPath;
use crate::node_id::NodeId;
use ahash::RandomState;
use bytes::Bytes;
use papaya::Operation;
use std::sync::{
    atomic::{AtomicU64, AtomicUsize, Ordering},
    Arc, Mutex, OnceLock, PoisonError,
};
use tokio::sync::watch;
use tracing::warn;

/// Core-side observer of quorum-ack evidence for a key — the Layer-I hook for the
/// consistency overlay. `apply_and_notify` calls [`observe`](QuorumObserver::observe)
/// on each registered observer for every incoming update on the tracked key. The
/// upper `kv_quorum` layer implements this on its `QuorumAckTracker`; core holds only
/// the trait object, never the concrete type ("consistency as a service": the overlay
/// lives above; core provides the notification mechanism, not the ack-counting law).
pub trait QuorumObserver: Send + Sync {
    /// Record that `sender` (an `id_hash`) confirmed the tracked key at `timestamp`.
    ///
    /// `sender` is the update's **originating** node, preserved unchanged across every
    /// forwarding hop — not the peer that relayed it. That distinction is what
    /// [`observe_update`](Self::observe_update) exists to make visible; see its note.
    fn observe(&self, sender: u64, timestamp: u64);

    /// Record an observation carrying the update's **identity**: its origin, HLC stamp,
    /// dedup nonce, and the [`content_hash`](crate::receipt::content_hash) of the payload
    /// that was applied.
    ///
    /// `apply_and_notify` calls this; the default delegates to [`observe`](Self::observe)
    /// so implementations written before the contracts axis keep compiling and behaving
    /// exactly as they did. An observer that needs to tell *this* payload from a newer
    /// overwrite of the same key overrides it (contracts axis item 1 PR 4a).
    fn observe_update(&self, sender: u64, timestamp: u64, nonce: u64, content_hash: u64) {
        let _ = (nonce, content_hash);
        self.observe(sender, timestamp);
    }
}

/// Copy-on-write list of quorum observers for one key, stored in
/// [`KvState::quorum_trackers`]. `kv_quorum`'s install/remove replace it atomically
/// via `compute`, so `apply_and_notify` reads a coherent snapshot in one lookup.
pub type QuorumTrackerList = Arc<Vec<Arc<dyn QuorumObserver>>>;

/// Layer II watch-channel map. Maps a key to a `watch::Sender` that fires whenever
/// the key's value changes in the store. Written by `GossipAgent::subscribe` (Layer II)
/// and notified by `apply_and_notify` (Layer I/II bridge). Co-located in `KvState`
/// because subscriptions share KvState's lifetime and are always distributed together —
/// separating them would require threading a second Arc through every context struct.
///
/// The sender is `Arc`-wrapped so a subscriber can confirm, after subscribing, that the sender it
/// took is still the registered one ([`subscribe_key_watch`], ER8-F1) — the same `ptr_eq` confirm
/// the prefix map's [`subscribe_prefix_watch`] makes.
pub type KvSubscriptions = Arc<papaya::HashMap<Arc<str>, Arc<watch::Sender<Option<Bytes>>>>>;

/// Pure Layer I storage bundle — everything the gossip KV store needs without
/// any Layer II signalling concerns.
///
/// Wrapped inside [`KvState`], which adds the Layer II `subscriptions` field.
/// All existing callers reach these fields through `KvState`'s `Deref`
/// implementation, so no call sites need to change when the two concerns are
/// discussed separately.
pub struct KvStore {
    pub store:             Arc<papaya::HashMap<Arc<str>, StoreEntry>>,
    pub prefix_index:      Arc<PrefixIndex>,
    /// Striped locks serialising secondary-index reconciliation per key hash.
    /// The store CAS in [`apply_and_notify`] is lock-free, so two winning
    /// writers to the same key can reach the index-maintenance step in the
    /// opposite order of their CASes; the stripe lock + store re-read makes
    /// the final index state always match the final store state. Never held
    /// across `await` (apply_and_notify is synchronous); no other lock is
    /// acquired while a stripe is held.
    pub index_stripes:     Arc<[Mutex<()>; INDEX_STRIPES]>,
    /// Secondary index for O(1) cap/req lookups by (namespace, name).
    /// Outer key: `"{seg}/{ns}/{name}"` (e.g. `"cap/compute/text-gen"`).
    /// Inner key: the full store key (`"cap/{node}/{ns}/{name}"`).
    /// Maintained alongside `prefix_index` in `apply_and_notify`.
    pub cap_ns_index:      Arc<PrefixIndex>,
    /// Secondary index for O(scope) reads of a **scoped namespace**: a key under `"{prefix}{scope}/…"`,
    /// for a prefix in [`scoped_prefixes`](Self::scoped_prefixes), is filed under the outer key
    /// `"{prefix}{scope}"`. A read index only — it never conditions a write; maintained alongside
    /// `cap_ns_index` in `apply_and_notify`, live keys only.
    pub scope_index:       Arc<PrefixIndex>,
    /// The scopes of each registered prefix: outer key the prefix itself, inner keys the scope-index outer
    /// keys filed under it. So [`scopes_under`] a registered prefix visits that prefix's scopes only, never
    /// another prefix's (post-360 row K2, #642's review round 5: a tally read must not walk every consensus
    /// slot). Added to on every live insert into [`scope_index`](Self::scope_index); a scope whose bucket
    /// has emptied is pruned by the reader that finds it so, and re-added by the next insert.
    pub scope_roster:      Arc<PrefixIndex>,
    /// The prefixes [`scope_index`](Self::scope_index) files keys under — fixed at construction by the
    /// layer above ([`KvState::with_scoped_prefixes`]); empty by default. Core names none itself.
    pub scoped_prefixes:   Arc<[Arc<str>]>,
    /// **Test-only** frame filter (feature `test-frame-filter`, enabled only by `mycelium`'s lib tests): predicates that drop matching inbound frames on
    /// the receive path, so a test can withhold a real frame from a node instead of editing its store.
    #[cfg(any(test, feature = "test-frame-filter"))]
    pub frame_filter:      Arc<papaya::HashMap<u64, FrameFilterFn>>,
    pub hash_acc:          Arc<AtomicU64>,
    pub dropped_frames:    Arc<AtomicU64>,
    /// Times an Individual-scoped frame (RPC request/response, consensus vote)
    /// had no direct route to its target and fell back to flooding. Non-zero
    /// is correct behaviour but signals topology pressure: RPC-heavy pairs
    /// without direct peering pay relay latency.
    pub individual_flood_fallbacks: Arc<AtomicU64>,
    pub max_store_entries: usize,
    /// Exact count of **live** (non-tombstone) entries, maintained inline by
    /// [`apply_and_notify`] on every winning CAS. Authoritative for the `max_store_entries`
    /// cap, which the config contract defines over *live* entries — tombstones occupy map
    /// slots but must not count toward it, and an overwrite of an already-live key must not be
    /// capped (dropping a newer overwrite freezes a stale value that anti-entropy re-applies
    /// then re-drops every round → permanent silent divergence; audit 2026-07-15 pass 2). The
    /// GC task's separate periodic recount (`tasks.rs`) feeds `system_stats`; this counter is
    /// the write-path-exact one the gate consults.
    pub live_count:        Arc<AtomicUsize>,
    /// Live-entry slots **held** for writes not yet applied ([`SlotReservation`], engineering review ER43 S1): every
    /// new-key live apply holds one across its check and its insert, and the required-sync path holds one from before
    /// its WAL sync until its apply, so the record it synced is the one that gets the slot. The cap counts
    /// `live_count + reserved_slots`. An atomic only: no lock, no lock-order row.
    pub reserved_slots:    Arc<AtomicUsize>,
    /// Monotonic counter bumped whenever a `grp/` key is written or tombstoned.
    /// `cached_group_members` uses this to detect remote membership changes without
    /// scanning the store — the cached roster is stale if the counter has advanced.
    pub grp_generation:    Arc<AtomicU64>,
    /// Push-based prefix watch channels. `apply_and_notify` increments the `u64` counter
    /// for any registered prefix that matches a changed key. Watchers use `changed().await`
    /// rather than polling. Created lazily via `GossipAgent::subscribe_prefix`.
    pub prefix_watchers: Arc<papaya::HashMap<Arc<str>, Arc<watch::Sender<u64>>>>,
    /// Per-subscriber prefix watch channels with per-entry predicates.
    /// `apply_and_notify` wakes an entry only if `update.key.starts_with(prefix)`
    /// AND `predicate(&update.key)` returns `true`. Keyed by a monotonic id
    /// allocated from [`KvState::next_pred_watcher_id`]; one entry per
    /// registration (no sharing).
    pub prefix_predicate_watchers: Arc<papaya::HashMap<u64, PrefixPredicateWatcher>>,
    /// Monotonic id allocator for [`KvState::prefix_predicate_watchers`].
    pub next_pred_watcher_id: Arc<AtomicU64>,
    /// Cache of peer `LocalityPath`s populated by `apply_and_notify` from
    /// `cap/{node_id}/locality/self` writes. Used on hot gossip-forwarding paths
    /// (locality-aware fan-out scoring) without re-decoding the KV entry per message.
    pub peer_localities: Arc<papaya::HashMap<NodeId, LocalityPath>>,
    /// Per-key durability trackers installed by `set_with_min_acks`. Each key
    /// holds a copy-on-write *list* so concurrent same-key callers coexist;
    /// `apply_and_notify` calls `observe(sender, timestamp)` on every tracker
    /// in the list for every incoming update. Mutate only via
    /// `kv_quorum::{install_tracker, remove_tracker}`.
    pub quorum_trackers: Arc<papaya::HashMap<Arc<str>, QuorumTrackerList>>,
}

/// Bundled KV-path state shared across connection handlers, consensus tasks,
/// and opacity governors.
///
/// Holds a [`KvStore`] (Layer I) plus `subscriptions` (Layer II watch channels).
/// The `Deref<Target = KvStore>` impl means all callers can reach `kv_state.store`,
/// `kv_state.dropped_frames`, etc. without knowing about the split — no call-site
/// changes required.
///
/// `apply_and_notify` is the **single Layer I/II crossing point**: it writes to
/// `KvStore` and then notifies both `KvStore::prefix_watchers` (Layer I push
/// channels) and `KvState::subscriptions` (Layer II watch channels). All other
/// code treats Layer I and Layer II as independent concerns.
///
/// ## papaya pin() guard invariant
///
/// All papaya maps are accessed through a *pinned epoch guard* (`map.pin()`).
/// Guards **must not be held across `await` points** — holding one suspends
/// the papaya epoch-reclamation collector, causing unbounded memory growth.
/// Every call site in this module and in `connection.rs` follows this rule:
/// pin, do the synchronous work, drop the guard, then await.  Reviewers: if
/// you add an `await` inside a block that already holds a `pin()` guard,
/// extract the result first and drop the guard before awaiting.
pub struct KvState {
    /// Layer I storage (accessed via Deref).
    pub kv_store: KvStore,
    /// Layer II watch channels. See [`KvSubscriptions`] for design notes.
    pub subscriptions: KvSubscriptions,
}

impl std::ops::Deref for KvState {
    type Target = KvStore;
    #[inline(always)]
    fn deref(&self) -> &KvStore { &self.kv_store }
}

/// One per-subscriber predicate registration in [`KvStore::prefix_predicate_watchers`].
/// `prefix` gates the cheap `starts_with` first; `predicate` runs only when the
/// prefix matches and is allowed to be more expensive.
pub struct PrefixPredicateWatcher {
    pub prefix:    Arc<str>,
    pub predicate: Arc<dyn Fn(&str) -> bool + Send + Sync>,
    pub tx:        Arc<watch::Sender<u64>>,
}

impl KvState {
    /// Constructs a new, empty `KvState` wrapped in an `Arc`.
    ///
    /// All sub-Arcs are created here so callers own a single `Arc<KvState>` rather
    /// than building five independent Arcs and threading them separately.
    pub fn new(max_store_entries: usize) -> Arc<Self> {
        Self::with_scoped_prefixes(max_store_entries, &[])
    }

    /// [`new`](Self::new), with the prefixes the scope index files keys under (see
    /// [`KvStore::scoped_prefixes`]). Set before any key is applied — a WAL replay included — so the
    /// index is complete; it cannot change afterwards.
    pub fn with_scoped_prefixes(max_store_entries: usize, scoped_prefixes: &[&str]) -> Arc<Self> {
        Arc::new(Self {
            kv_store: KvStore {
                store:             Arc::new(papaya::HashMap::new()),
                prefix_index:      Arc::new(PrefixIndex::new()),
                index_stripes:     Arc::new(std::array::from_fn(|_| Mutex::new(()))),
                cap_ns_index:      Arc::new(PrefixIndex::new()),
                scope_index:       Arc::new(PrefixIndex::new()),
                scope_roster:      Arc::new(PrefixIndex::new()),
                scoped_prefixes:   scoped_prefixes.iter().map(|p| Arc::from(*p)).collect(),
                #[cfg(any(test, feature = "test-frame-filter"))]
                frame_filter:      Arc::new(papaya::HashMap::new()),
                hash_acc:          Arc::new(AtomicU64::new(0)),
                dropped_frames:    Arc::new(AtomicU64::new(0)),
                individual_flood_fallbacks: Arc::new(AtomicU64::new(0)),
                max_store_entries,
                live_count:        Arc::new(AtomicUsize::new(0)),
                reserved_slots:    Arc::new(AtomicUsize::new(0)),
                grp_generation:    Arc::new(AtomicU64::new(0)),
                prefix_watchers:           Arc::new(papaya::HashMap::new()),
                prefix_predicate_watchers: Arc::new(papaya::HashMap::new()),
                next_pred_watcher_id:      Arc::new(AtomicU64::new(0)),
                peer_localities:           Arc::new(papaya::HashMap::new()),
                quorum_trackers:           Arc::new(papaya::HashMap::new()),
            },
            subscriptions: Arc::new(papaya::HashMap::new()),
        })
    }
}

/// Secondary index for O(1) bucket + O(k) prefix scan.
///
/// Maps the first path segment of a key (e.g. `"grp"`, `"load"`, `"svc"`) to
/// the set of live full keys under that segment. Only live (non-tombstone) keys
/// are tracked; tombstoned keys are removed.
///
/// Reconciled in [`apply_and_notify`] under a [`KvStore::index_stripes`] lock:
/// after a winning store CAS, the writer re-reads the stored entry and sets
/// index membership to match it, so concurrent writers to the same key cannot
/// leave the index diverged from the store (M2 Run-18 finding). Allows
/// `GossipAgent::scan_prefix` to skip the full store and iterate only the
/// matching bucket — O(|bucket|) instead of O(|store|).
pub type PrefixIndex = papaya::HashMap<Arc<str>, Arc<papaya::HashMap<Arc<str>, ()>>>;

/// Stripe count for [`KvStore::index_stripes`]. Power of two; selected by
/// key hash, so contention is per-colliding-key, not global.
pub const INDEX_STRIPES: usize = 64;

#[inline]
fn prefix_seg(key: &str) -> Option<&str> {
    key.find('/').map(|i| &key[..i])
}

/// The prefix-index bucket that holds **every** key starting with `prefix`: its first path segment, when `prefix`
/// contains a `/` — every such key then has that same first segment. `None` for a prefix with no `/`: the keys under
/// `"grp"` are in the `grp`, `grpx`, … buckets and, with no `/` at all, in none, so only a full scan sees them all
/// (ER16, R8-02: the slash-less prefix used to read the one bucket named like it). Every scan that reads the index
/// for a caller's prefix asks here.
#[inline]
pub fn indexed_segment(prefix: &str) -> Option<&str> {
    prefix.find('/').map(|i| &prefix[..i])
}

/// Inserts `key` into the `seg` bucket, creating the bucket if absent.
pub fn prefix_index_insert(index: &PrefixIndex, key: Arc<str>) {
    let Some(seg) = prefix_seg(&key) else { return };
    let guard = index.pin();
    if let Some(bucket) = guard.get(seg) {
        bucket.pin().insert(key, ());
        return;
    }
    // Pre-insert the key so it lands atomically with bucket creation when we win.
    let new_bucket: Arc<papaya::HashMap<Arc<str>, ()>> = Arc::new(papaya::HashMap::new());
    new_bucket.pin().insert(Arc::clone(&key), ());
    let result = guard.compute(Arc::from(seg), |existing| match existing {
        Some(_) => papaya::Operation::Abort(()),
        None    => papaya::Operation::Insert(Arc::clone(&new_bucket)),
    });
    // Concurrent racer installed their bucket first; insert into theirs.
    if let papaya::Compute::Aborted(_) = result
        && let Some(bucket) = guard.get(seg) {
            bucket.pin().insert(key, ());
        }
}

/// Removes `key` from the `seg` bucket (no-op if absent).
pub fn prefix_index_remove(index: &PrefixIndex, key: &Arc<str>) {
    let Some(seg) = prefix_seg(key) else { return };
    if let Some(bucket) = index.pin().get(seg) {
        bucket.pin().remove(key.as_ref());
    }
}

/// Extracts the cap-ns identity key from a full `cap/` or `req/` store key.
/// `cap/{node}/{ns}/{name}` → `"cap/{ns}/{name}"` (and similarly for `req/`).
/// Returns `None` for keys with a different prefix or malformed shape.
pub fn cap_ns_index_key(key: &str) -> Option<Arc<str>> {
    let mut parts = key.splitn(4, '/');
    let seg  = parts.next()?;
    if seg != "cap" && seg != "req" { return None; }
    let _node = parts.next()?;
    let ns   = parts.next()?;
    let name = parts.next()?;
    Some(Arc::from(format!("{seg}/{ns}/{name}").as_str()))
}

/// The scope-index outer key of `key`: `"{prefix}{scope}"` for a key `"{prefix}{scope}/…"` under one of
/// `prefixes` ([`KvStore::scoped_prefixes`]); `None` otherwise.
pub fn scope_index_key(prefixes: &[Arc<str>], key: &str) -> Option<Arc<str>> {
    for prefix in prefixes {
        if let Some(rest) = key.strip_prefix(prefix.as_ref())
            && let Some(i) = rest.find('/') {
                return Some(Arc::from(&key[..prefix.len() + i]));
            }
    }
    None
}

/// Every live `(key, value)` filed under `outer` in the scope index — O(keys in the scope).
pub fn scan_scope(kv: &KvState, outer: &str) -> Vec<(Arc<str>, Bytes)> {
    let store_guard = kv.store.pin();
    let idx_guard = kv.scope_index.pin();
    let Some(bucket) = idx_guard.get(outer) else { return Vec::new() };
    let mut out: Vec<(Arc<str>, Bytes)> = bucket.pin().iter()
        .filter_map(|(key, _)| {
            let data = store_guard.get(key.as_ref())?.data.clone()?;
            Some((Arc::clone(key), data))
        })
        .collect();
    out.sort_unstable_by(|a, b| a.0.cmp(&b.0));
    out
}

/// The scope-index outer keys under `prefix` (one per scope that has live keys).
pub fn scopes_under(kv: &KvState, prefix: &str) -> Vec<Arc<str>> {
    scopes_under_visiting(kv, prefix).0
}

/// [`scopes_under`], with the number of index entries it visited: for a registered prefix, that prefix's
/// scopes only ([`KvStore::scope_roster`]); for any other prefix, the whole scope index.
pub fn scopes_under_visiting(kv: &KvState, prefix: &str) -> (Vec<Arc<str>>, usize) {
    if kv.scoped_prefixes.iter().any(|p| p.as_ref() == prefix) {
        let Some(roster) = kv.scope_roster.pin().get(prefix).cloned() else { return (Vec::new(), 0) };
        let index = kv.scope_index.pin();
        let mut visited = 0;
        let mut live = Vec::new();
        for (outer, _) in roster.pin().iter() {
            visited += 1;
            if index.get(outer.as_ref()).is_some_and(|b| !b.pin().is_empty()) {
                live.push(Arc::clone(outer));
            } else {
                // Prune, then re-check: an insert that raced the check has put its key in the bucket before
                // adding the scope here, so either this re-check sees the key or the insert re-adds the scope.
                roster.pin().remove(outer.as_ref());
                if index.get(outer.as_ref()).is_some_and(|b| !b.pin().is_empty()) {
                    roster.pin().insert(Arc::clone(outer), ());
                    live.push(Arc::clone(outer));
                }
            }
        }
        live.sort_unstable();
        return (live, visited);
    }
    let index = kv.scope_index.pin();
    let visited = index.len();
    let mut live: Vec<Arc<str>> = index.iter()
        .filter(|(outer, bucket)| outer.starts_with(prefix) && !bucket.pin().is_empty())
        .map(|(outer, _)| Arc::clone(outer))
        .collect();
    live.sort_unstable();
    (live, visited)
}

/// What the test-only frame filter sees of an inbound frame.
#[cfg(any(test, feature = "test-frame-filter"))]
pub enum FrameView<'a> {
    /// A KV update — a gossiped `Data`/`SignedData` frame (`sender` its originator), or an
    /// anti-entropy entry (`sender` the peer that answered, as this connection last heard it name
    /// itself; `0` before it has).
    Kv { key: &'a str, sender: u64 },
    /// A signal.
    Signal { kind: &'a str, payload: &'a [u8], sender: u64 },
}

/// A frame-filter predicate: `true` drops the frame.
#[cfg(any(test, feature = "test-frame-filter"))]
pub type FrameFilterFn = Arc<dyn Fn(&FrameView<'_>) -> bool + Send + Sync>;

/// Whether the test-only frame filter drops `view` on this node.
#[cfg(any(test, feature = "test-frame-filter"))]
pub fn frame_filtered(kv: &KvState, view: &FrameView<'_>) -> bool {
    kv.frame_filter.pin().iter().any(|(_, f)| f(view))
}

/// Inserts `inner_key` into the `outer` bucket of `index`, creating the bucket if absent.
pub fn index_bucket_insert(index: &PrefixIndex, outer: Arc<str>, inner: Arc<str>) {
    let guard = index.pin();
    if let Some(bucket) = guard.get(outer.as_ref()) {
        bucket.pin().insert(inner, ());
        return;
    }
    let new_bucket: Arc<papaya::HashMap<Arc<str>, ()>> = Arc::new(papaya::HashMap::new());
    new_bucket.pin().insert(Arc::clone(&inner), ());
    let outer_clone = Arc::clone(&outer);
    let result = guard.compute(outer, |existing| match existing {
        Some(_) => papaya::Operation::Abort(()),
        None    => papaya::Operation::Insert(Arc::clone(&new_bucket)),
    });
    if let papaya::Compute::Aborted(_) = result
        && let Some(bucket) = guard.get(outer_clone.as_ref()) {
            bucket.pin().insert(inner, ());
        }
}

/// Removes `inner_key` from the `outer` bucket (no-op if absent).
pub fn index_bucket_remove(index: &PrefixIndex, outer: &str, inner: &str) {
    if let Some(bucket) = index.pin().get(outer) {
        bucket.pin().remove(inner);
    }
}

static KEY_POOL: OnceLock<papaya::HashMap<Arc<str>, Arc<str>>> = OnceLock::new();

fn key_pool() -> &'static papaya::HashMap<Arc<str>, Arc<str>> {
    KEY_POOL.get_or_init(papaya::HashMap::new)
}

/// Returns the current number of entries in the intern pool.
/// Zero if `intern_keys = false` and no key has ever been interned.
/// Returns the current number of entries in the intern pool.
pub fn intern_pool_len() -> usize {
    KEY_POOL.get().map_or(0, |p| p.len())
}

/// Evicts pool entries that have no external holders (pool-only `Arc` references).
///
/// Iterates the pool and removes any entry whose value `Arc::strong_count` is 1 —
/// meaning only the pool itself holds the allocation and no caller is currently
/// using it. Stops once the pool shrinks to `target` entries.
///
/// Called from the GC task when `intern_max_keys > 0` and `pool_len > intern_max_keys`,
/// allowing the pool to reclaim unused keys rather than simply refusing new inserts.
pub fn shrink_intern_pool(target: usize) {
    let pool = key_pool();
    if pool.len() <= target { return; }
    let guard = pool.pin();
    let candidates: Vec<Arc<str>> = guard
        .iter()
        .filter_map(|(k, v)| {
            // strong_count == 1 means only the pool holds this Arc — safe to evict.
            if Arc::strong_count(v) == 1 { Some(Arc::clone(k)) } else { None }
        })
        .take(pool.len().saturating_sub(target))
        .collect();
    for key in candidates {
        guard.compute(Arc::clone(&key), |existing| match existing {
            // Re-check inside compute: abort if someone grabbed the Arc since we sampled.
            Some((_, v)) if Arc::strong_count(v) == 1 => papaya::Operation::Remove,
            _ => papaya::Operation::Abort(()),
        });
        if pool.len() <= target { break; }
    }
}

/// Process-wide key interning pool. Returns a shared `Arc<str>` for a given
/// key string — after the first call for a key, all subsequent calls return
/// the same allocation. This eliminates one heap allocation per received
/// gossip message for workloads with a bounded key set.
///
/// `max_keys`: when > 0, new keys are not inserted once the pool reaches that size;
/// the caller receives its own `Arc<str>` clone instead. Keys already in the pool
/// at the time the cap is hit continue to be shared. Set `max_keys = 0` for no cap.
pub fn intern_key(key: Arc<str>, max_keys: usize) -> Arc<str> {
    let pool = key_pool();
    let guard = pool.pin();
    // Fast path: already interned.
    if let Some(existing) = guard.get(&*key) {
        return Arc::clone(existing);
    }
    // Pool cap: skip insertion once the limit is reached.
    if max_keys > 0 && pool.len() >= max_keys {
        return key;
    }
    // Slow path: CAS-insert. The callback may retry on contention; each attempt
    // clones `key` cheaply (O(1) Arc refcount bump), so no Option-slot trick is needed.
    match guard.compute(Arc::clone(&key), |existing| match existing {
        Some(_) => papaya::Operation::Abort(()),
        None    => papaya::Operation::Insert(Arc::clone(&key)),
    }) {
        papaya::Compute::Inserted(_, v) => Arc::clone(v),
        _ => guard.get(&*key).cloned().unwrap_or(key),
    }
}

/// A store entry with timestamp for LWW conflict resolution.
/// `data: None` = tombstone; kept until it ages out to prevent key resurrection.
#[derive(Clone, Debug)]
pub struct StoreEntry {
    pub data: Option<Bytes>,
    pub timestamp: u64,
}

/// Fixed-seed hash state used by both `store_hash` and `apply_and_notify` so the
/// incremental accumulator and the full-scan produce identical values.
static HASH_SEED: OnceLock<RandomState> = OnceLock::new();
fn hash_seed() -> &'static RandomState {
    HASH_SEED.get_or_init(|| RandomState::with_seeds(1, 2, 3, 4))
}

/// The value's contribution to the anti-entropy digest. Folding the value in (not just
/// `hash(key) ^ timestamp`) is what makes two entries with the *same* `(key, timestamp)` but
/// *different* values produce *different* digests — otherwise the equal-digest fast-path in
/// anti-entropy certifies a value-only divergence as "converged" and never repairs it, leaving
/// permanent silent divergence (audit 2026-07-15). Deterministic (fixed `hash_seed`) so every
/// node computes the same term. `None` (a tombstone) contributes 0 — it is not folded live.
#[inline]
fn entry_value_hash(data: &Option<Bytes>) -> u64 {
    match data {
        Some(b) => hash_seed().hash_one(b.as_ref()),
        None    => 0,
    }
}

/// O(1) store hash read — returns the value of the incremental XOR accumulator.
///
/// The accumulator is maintained by `apply_and_notify` on every live write or
/// tombstone. Use this in production; `store_hash` (full scan) is kept for tests
/// and one-shot re-seeding after a snapshot import.
pub fn store_hash_acc(acc: &AtomicU64) -> u64 {
    acc.load(Ordering::Relaxed)
}

/// Computes a stable XOR-hash of all live (key, timestamp) pairs in the store.
///
/// Uses a fixed-seed `AHasher` so the value is identical across processes for the
/// same set of entries. Tombstones are excluded: they are not part of the live data
/// set and GC'd at different times on different nodes, which would cause spurious
/// mismatches. Returns 0 only when the store is empty; 0 is the "no digest" sentinel
/// in `WireMessage::StateRequest` so an empty store still triggers a full snapshot.
/// In practice a non-empty store almost never XORs to 0 (probability < 1 in 2^64).
///
/// Used in tests to seed a fresh accumulator and verify accumulator correctness.
/// Production code uses [`store_hash_acc`] instead. `test-support` exposes it to the
/// full crate's tests across the crate boundary.
#[cfg(any(test, feature = "test-support"))]
pub fn store_hash(store: &papaya::HashMap<Arc<str>, StoreEntry>) -> u64 {
    let rs = hash_seed();
    let guard = store.pin();
    let mut combined: u64 = 0;
    for (k, v) in guard.iter() {
        if v.data.is_some() {
            combined ^= rs.hash_one(k.as_bytes()) ^ v.timestamp ^ entry_value_hash(&v.data);
        }
    }
    combined
}

/// Number of anti-entropy Merkle buckets. Power of two so the bucket index is a
/// mask of the key hash. 256 × `u64` = a 2 KiB digest carried in `StateRequest`
/// (wire v12), independent of the entry count — replacing the v11 full
/// key→timestamp index (`O(keys)`) with an `O(buckets)` request and an
/// `O(divergent buckets)` response.
pub const ANTI_ENTROPY_BUCKETS: usize = 256;

/// Per-bucket XOR digest of the **live** store (tombstones excluded, matching
/// [`store_hash`]). Key `k` lands in bucket `hash(k) & (BUCKETS-1)` and contributes
/// `hash(k) ^ timestamp` — the same per-entry term `store_hash` folds, so
/// `digest.iter().fold(0, ^)) == store_hash_acc`. XOR makes the fold
/// order-independent over the lock-free store; two converged stores produce
/// identical digests and a single differing key flips exactly one bucket.
pub fn store_bucket_hashes(kv: &KvState) -> Vec<u64> {
    let rs = hash_seed();
    let mut buckets = vec![0u64; ANTI_ENTROPY_BUCKETS];
    let guard = kv.store.pin();
    for (k, v) in guard.iter() {
        if v.data.is_some() {
            let h = rs.hash_one(k.as_bytes());
            buckets[(h as usize) & (ANTI_ENTROPY_BUCKETS - 1)] ^= h ^ v.timestamp ^ entry_value_hash(&v.data);
        }
    }
    buckets
}

/// Bucket index for `key`, consistent with [`store_bucket_hashes`]. Used by the
/// anti-entropy responder to select entries from buckets the requester reports
/// as divergent.
#[inline]
pub fn bucket_for_key(key: &str) -> usize {
    (hash_seed().hash_one(key.as_bytes()) as usize) & (ANTI_ENTROPY_BUCKETS - 1)
}

/// LWW comparison: does the incoming write replace the current entry?
///
/// - Different timestamps: strictly newer wins (unchanged).
/// - Equal timestamps, incoming tombstone over **live data**: tombstone wins (unchanged — deletes
///   are never resurrected by a concurrent same-timestamp data write).
/// - Equal timestamps, incoming tombstone over **the same tombstone**: nothing to replace — it is
///   the same record (ER17, R8-06). Before, it "won", so anti-entropy's re-send of a divergent
///   bucket's tombstones reported `Applied` and woke every watcher over those keys each round.
/// - Equal timestamps, current entry is a tombstone: data loses (unchanged).
/// - Equal timestamps, **data vs data: lexicographically greater value wins.**
///   This tiebreak is deterministic and order-independent, so two nodes that
///   apply the same pair of concurrent equal-timestamp writes in opposite
///   orders converge to the same value. Without it they diverge permanently —
///   and undetectably, because the anti-entropy digest hashes (key, timestamp)
///   only and is identical on both sides. Equal timestamps are reachable in
///   practice: two writers in the same wall-clock millisecond whose HLCs have
///   not yet observed each other both stamp `(ms, logical=0)`.
#[inline]
pub(crate) fn lww_wins(incoming_ts: u64, incoming_tombstone: bool, incoming_val: &Option<Bytes>, curr: &StoreEntry) -> bool {
    if incoming_ts != curr.timestamp {
        return incoming_ts > curr.timestamp;
    }
    if incoming_tombstone { return curr.data.is_some(); }
    match (&curr.data, incoming_val) {
        (None, _)          => false,    // tie against a tombstone: data never resurrects
        (Some(c), Some(v)) => v > c,    // deterministic concurrent-data tiebreak
        (Some(_), None)    => false,    // unreachable: !tombstone ⇒ val is Some
    }
}

#[cfg(test)]
thread_local! {
    /// Test hook: run once between reading a live prefix sender and subscribing to it, to force the
    /// interleaving [`subscribe_prefix_watch`] must survive.
    static BEFORE_PREFIX_SUBSCRIBE: std::cell::RefCell<Option<Box<dyn FnOnce()>>> = const { std::cell::RefCell::new(None) };
    /// Test hook: run once between reading a live per-key sender and subscribing to it ([`subscribe_key_watch`]).
    static BEFORE_KEY_SUBSCRIBE: std::cell::RefCell<Option<Box<dyn FnOnce()>>> = const { std::cell::RefCell::new(None) };
    /// Test hook: run once between reading the store for a new per-key sender's first value and registering it.
    static BEFORE_KEY_INSERT: std::cell::RefCell<Option<Box<dyn FnOnce()>>> = const { std::cell::RefCell::new(None) };
}

/// A receiver on the per-key watcher for `key` — the one sender per key that [`apply_and_notify`] sends each
/// write of the key to, created when absent or closed. The one implementation behind `KvHandle::subscribe` and
/// `ops::kv_subscribe` (ER8-F1).
///
/// **The check-then-subscribe window**, as [`subscribe_prefix_watch`] closes it for prefixes: between reading a
/// live sender and subscribing to it, its last other receiver can drop and an evictor can remove it
/// ([`apply_and_notify`]'s conditional `Remove`, the GC tick's in `src/agent/tasks.rs`), and a receiver taken on
/// the evicted sender is never sent to again. So after subscribing, the subscriber re-inserts the same `Arc` in a
/// `compute` that succeeds only while it is still the registered sender, and otherwise drops the receiver and looks
/// again; the evictors' `compute`s re-check `is_closed` at their CAS, so whichever lands second sees the other.
///
/// **The first value's window.** A new sender starts with the store's value, read before the sender is registered;
/// a write that lands in between is applied to the store and finds no sender to tell. So once its sender is
/// registered, the subscriber reads the store again **inside** `send_if_modified` — under the channel's write
/// lock, which a writer's `send` also takes, after its store write — and replaces the value if it changed: a
/// writer that sends later sends its own, newer value; one that sent earlier wrote the store first, so the
/// re-read sees it. Both closures clone per invocation (papaya rule 1).
pub fn subscribe_key_watch(kv: &KvState, key: Arc<str>) -> watch::Receiver<Option<Bytes>> {
    loop {
        let guard = kv.subscriptions.pin();
        if let Some(tx) = guard.get(&key).filter(|tx| !tx.is_closed()).map(Arc::clone) {
            #[cfg(test)]
            if let Some(hook) = BEFORE_KEY_SUBSCRIBE.with(|h| h.borrow_mut().take()) { hook(); }
            let rx = tx.subscribe();
            let confirmed = guard.compute(Arc::clone(&key), |existing| match existing {
                Some((_, current)) if Arc::ptr_eq(current, &tx) => Operation::Insert(Arc::clone(&tx)),
                _ => Operation::Abort(()),
            });
            if matches!(confirmed, papaya::Compute::Updated { .. }) {
                return rx;
            }
            continue; // evicted under us: `rx` is on an orphan, drop it and look again
        }
        let current = kv.store.pin().get(&*key).and_then(|e| e.data.clone());
        let (new_tx, rx) = watch::channel(current);
        let new_tx = Arc::new(new_tx);
        #[cfg(test)]
        if let Some(hook) = BEFORE_KEY_INSERT.with(|h| h.borrow_mut().take()) { hook(); }
        let result = guard.compute(Arc::clone(&key), |existing| match existing {
            Some((_, tx)) if !tx.is_closed() => Operation::Abort(()),
            _ => Operation::Insert(Arc::clone(&new_tx)),
        });
        if matches!(result, papaya::Compute::Inserted(..) | papaya::Compute::Updated { .. }) {
            new_tx.send_if_modified(|held| {
                let now = kv.store.pin().get(&*key).and_then(|e| e.data.clone());
                if *held == now { return false; }
                *held = now;
                true
            });
            return rx;
        }
    }
}

/// A receiver on the prefix watcher for `prefix` — the one sender per prefix that
/// [`apply_and_notify`] bumps on every write under it, created when absent or closed. The one
/// implementation behind `KvHandle::subscribe_prefix` and the full crate's gateway watchers.
///
/// **The check-then-subscribe window** (engineering review ER8's review; papaya rule 2, never act on a stale
/// read). Between reading a live sender and subscribing to it, its last other receiver can drop and a writer
/// can evict it ([`apply_and_notify`]'s conditional `Remove`, or the GC tick's): a receiver taken on the
/// evicted sender is never notified again. So after subscribing, the subscriber **re-inserts the same `Arc`**
/// in a `compute`, which only succeeds while that sender is still the registered one. Papaya's compute is a
/// CAS on the entry, so the two serialise: if the evictor's CAS lands first, the re-insert sees another value
/// (or none) and aborts, and the subscriber drops its receiver and loops; if the re-insert lands first, an
/// evictor that judged the sender closed before the subscribe fails its CAS, re-runs its closure, and finds the
/// sender open (it has this receiver) — so it aborts. The closure clones per invocation (rule 1).
pub fn subscribe_prefix_watch(kv: &KvState, prefix: Arc<str>) -> watch::Receiver<u64> {
    loop {
        let guard = kv.prefix_watchers.pin();
        if let Some(tx) = guard.get(&prefix).filter(|tx| !tx.is_closed()).map(Arc::clone) {
            #[cfg(test)]
            if let Some(hook) = BEFORE_PREFIX_SUBSCRIBE.with(|h| h.borrow_mut().take()) { hook(); }
            let rx = tx.subscribe();
            let confirmed = guard.compute(Arc::clone(&prefix), |existing| match existing {
                Some((_, current)) if Arc::ptr_eq(current, &tx) => Operation::Insert(Arc::clone(&tx)),
                _ => Operation::Abort(()),
            });
            if matches!(confirmed, papaya::Compute::Updated { .. }) {
                return rx;
            }
            continue; // evicted under us: `rx` is on an orphan, drop it and look again
        }
        let (new_tx, rx) = watch::channel(0u64);
        let new_tx_arc   = Arc::new(new_tx);
        let mut slot     = Some(new_tx_arc);
        let result = guard.compute(Arc::clone(&prefix), |existing| match existing {
            Some((_, tx)) if !tx.is_closed() => Operation::Abort(()),
            _ => match slot.take() {
                Some(tx) => Operation::Insert(tx),
                None     => Operation::Abort(()),
            },
        });
        if matches!(result, papaya::Compute::Inserted(..) | papaya::Compute::Updated { .. }) {
            return rx;
        }
    }
}

/// Applies `update` using last-write-wins. Returns `true` if the store changed.
/// Conflict resolution is [`lww_wins`] — see its doc for the equal-timestamp rules.
/// Uses papaya `compute` for a single atomic CAS — no separate read then write.
#[cfg(test)]
pub fn apply_to_store(store: &papaya::HashMap<Arc<str>, StoreEntry>, update: &GossipUpdate) -> bool {
    let ts          = update.timestamp;
    let is_tombstone = update.is_tombstone;
    // Clone value once outside the callback (O(1) Bytes refcount bump).
    // The callback may be retried by papaya on CAS contention; capturing `val`
    // outside avoids re-cloning from `update` on every retry iteration.
    let val = if is_tombstone { None } else { Some(update.value.clone()) };

    let guard = store.pin();
    let result = guard.compute(Arc::clone(&update.key), |existing| {
        match existing {
            None => Operation::Insert(StoreEntry { data: val.clone(), timestamp: ts }),
            Some((_, curr)) => {
                if lww_wins(ts, is_tombstone, &val, curr) {
                    Operation::Insert(StoreEntry { data: val.clone(), timestamp: ts })
                } else {
                    Operation::Abort(())
                }
            }
        }
    });

    matches!(result, papaya::Compute::Inserted(..) | papaya::Compute::Updated { .. })
}

/// Applies `update` to the store, maintains the prefix index, then notifies any
/// subscriber watching that key.
///
/// When `kv.max_store_entries > 0` and the store's current size meets or exceeds that
/// limit, live (non-tombstone) writes are silently dropped. Tombstone writes are
/// always accepted — they reduce the live count and must propagate.
///
/// The incremental XOR accumulator in `kv.hash_acc` is updated atomically with the
/// store CAS: the old entry's live timestamp is captured *inside* the `compute`
/// callback, eliminating the TOCTOU window that existed when the old entry was read
/// before the CAS in a separate step. The callback resets its capture on each retry
/// so the final (successful) invocation always leaves the correct value.
///
/// Callers construct the [`GossipUpdate`] via
/// [`crate::framing::make_gossip_update`], which is the canonical write-side
/// factory for every higher layer — see that function's doc comment for the
/// placement rationale and the layers it serves.
/// [`apply_and_notify`], reporting the **local application** receipt (contracts axis item 1):
/// `Applied` when this operation's value is the one the store now holds, `Superseded` when a newer
/// value already held the key and LWW kept it. Superseded is not a failure — the operation lost a
/// race it was always subject to, and a reader sees the newer value.
///
/// `apply_and_notify` delegates here and discards the answer, so every existing call site is
/// unchanged.
pub fn apply_and_notify_reporting(kv: &KvState, update: &GossipUpdate) -> crate::receipt::LocalApplication {
    apply_and_notify_inner(kv, update, false)
}

pub fn apply_and_notify(kv: &KvState, update: &GossipUpdate) {
    let _ = apply_and_notify_inner(kv, update, false);
}

/// Would the live-entry cap (`max_store_entries`) refuse `update` **now** — the live entries plus the slots held
/// ([`KvStore::reserved_slots`]) at the cap? A read, not a reservation: a writer that must keep the answer across an
/// await (the required-sync path) takes a [`SlotReservation`] with [`reserve_slot`] instead.
///
/// The cap is defined over LIVE entries (config contract), so only a write that would INCREASE the live count is
/// subject to it: a live value for a key currently absent or tombstoned. Two things must escape the gate regardless of
/// `store.len()` — which counts tombstone slots and cannot see this distinction (audit 2026-07-15 pass 2):
///   1. An overwrite of an already-live key (does not grow the live set). Dropping it would freeze a stale value that
///      anti-entropy re-applies-then-re-drops every round — a permanent, self-perpetuating silent divergence.
///   2. A tombstone — it only reduces the live set.
pub fn cap_refuses(kv: &KvState, update: &GossipUpdate) -> bool {
    if kv.max_store_entries == 0 || update.is_tombstone || overwrites_live(kv, update) {
        return false;
    }
    kv.live_count.load(Ordering::SeqCst) + kv.reserved_slots.load(Ordering::SeqCst) >= kv.max_store_entries
}

fn overwrites_live(kv: &KvState, update: &GossipUpdate) -> bool {
    matches!(kv.store.pin().get(update.key.as_ref()), Some(e) if e.data.is_some())
}

/// One live-entry slot held for a write not yet applied (engineering review ER43 S1). Released on drop.
#[must_use = "a slot is held only while its reservation lives"]
pub struct SlotReservation {
    held: Arc<AtomicUsize>,
}

impl Drop for SlotReservation {
    fn drop(&mut self) {
        self.held.fetch_sub(1, Ordering::SeqCst);
    }
}

/// What [`reserve_slot`] answered.
pub enum Reserve {
    /// No cap, or a tombstone: nothing to hold.
    NotNeeded,
    /// A slot is held for this write until the reservation drops; [`apply_and_notify_reserved`] applies it without
    /// asking the cap again.
    Held(SlotReservation),
    /// The cap would refuse it: the live entries and the slots already held reach `max_store_entries`.
    Refused,
}

/// Hold a live-entry slot for `update` **before** an await that must not let another write take it — the required-sync
/// path's WAL sync (engineering review ER43 S1). The check is the counter's own read-modify-write: two reservers are
/// ordered by it, and every writer's new-key apply reserves the same way except replay, which uses
/// [`apply_and_notify_uncapped`], so a held slot is never given to anyone else.
///
/// An overwrite of a key live **now** is never refused (the cap's exemption) but still holds a slot when there is a
/// cap: the key may stop being live before the apply, and the record synced first must not then be the one refused.
/// That keeps the synced record's apply certain at the cost of one slot held while it syncs.
///
/// **The overshoot bound.** The store can exceed `max_store_entries` by at most the number of required-sync
/// overwrites in flight whose key was deleted between their reservation and their apply (each was admitted as an
/// overwrite, then applies as a new key into its own slot without asking the cap). The per-apply path has the same
/// shape: its overwrite test reads the store before its insert, so an overwrite whose key is deleted between that
/// read and the insert lands as a new key unasked — at most one per such concurrent apply. Nothing else adds a live
/// entry past the cap: every other new-key apply takes its slot by one atomic read-modify-write — except replay's
/// ([`apply_and_notify_uncapped`]), which applies no cap.
///
/// **One benign double count.** A slot is released after the apply has incremented `live_count`, so for that moment
/// the entry counts twice and a concurrent new key can be refused one early. It errs only toward refusing.
pub fn reserve_slot(kv: &KvState, update: &GossipUpdate) -> Reserve {
    if kv.max_store_entries == 0 || update.is_tombstone {
        return Reserve::NotNeeded;
    }
    let exempt = overwrites_live(kv, update);
    let ahead = kv.reserved_slots.fetch_add(1, Ordering::SeqCst);
    let reservation = SlotReservation { held: Arc::clone(&kv.reserved_slots) };
    if !exempt && kv.live_count.load(Ordering::SeqCst) + ahead >= kv.max_store_entries {
        drop(reservation);
        return Reserve::Refused;
    }
    Reserve::Held(reservation)
}

/// [`apply_and_notify_reporting`] **without the live-entry cap** — for **replay only** (the WAL and snapshot loaded at
/// start; ER43's review round 2, N1). Replay restores what the store applied before the crash: the cap is a runtime
/// admission rule, refused records are kept off the WAL, and LWW per key commutes, so the pre-crash state is rebuilt
/// whatever the WAL's order. Under the cap, in WAL order, a new key acknowledged after a tombstone freed its slot was
/// refused whenever the tombstone's record landed later — an acknowledged write lost. Never call it on a live path.
pub fn apply_and_notify_uncapped(kv: &KvState, update: &GossipUpdate) -> crate::receipt::LocalApplication {
    apply_and_notify_inner(kv, update, true)
}

/// [`apply_and_notify_reporting`] for a write that holds a [`SlotReservation`]: the cap is not asked again — the slot
/// is this write's. The reservation is released by its owner after this returns.
pub fn apply_and_notify_reserved(kv: &KvState, update: &GossipUpdate, _slot: &SlotReservation) -> crate::receipt::LocalApplication {
    apply_and_notify_inner(kv, update, true)
}

/// The cap warning's gate (#937's review, finding 4): at the cap, a bucket holding a refused key stays divergent, so every
/// anti-entropy pull re-sends it whole and every new key in it is refused again — a warning per key per pull. One warning
/// per [`CAP_WARN_EVERY_NS`] passes, naming how many it swallowed. **Process-wide**, shared by every node the process
/// runs: the store holds no node id, so the warning names the key and the cap, not the node. Atomics only: no lock, no
/// lock-order row.
static CAP_WARN_LAST_NS: AtomicU64 = AtomicU64::new(0);
static CAP_WARN_SUPPRESSED: AtomicU64 = AtomicU64::new(0);
const CAP_WARN_EVERY_NS: u64 = 10_000_000_000;

/// `Some(suppressed)` when a cap warning may be logged now, `None` when it is suppressed (and counted).
fn cap_warn_admit() -> Option<u64> {
    let now = crate::sim_seam::mono_now_ns().max(1);
    let last = CAP_WARN_LAST_NS.load(Ordering::Relaxed);
    if last != 0 && now.saturating_sub(last) < CAP_WARN_EVERY_NS
        || CAP_WARN_LAST_NS.compare_exchange(last, now, Ordering::Relaxed, Ordering::Relaxed).is_err()
    {
        CAP_WARN_SUPPRESSED.fetch_add(1, Ordering::Relaxed);
        return None;
    }
    Some(CAP_WARN_SUPPRESSED.swap(0, Ordering::Relaxed))
}

/// The apply itself, reporting which of the four outcomes occurred. "Nothing changed" is three
/// different truths — already current, superseded by something newer, or refused by the cap — and
/// the receipt must not flatten them (review, 2026-09-15).
fn apply_and_notify_inner(kv: &KvState, update: &GossipUpdate, slot_held: bool) -> crate::receipt::LocalApplication {
    use crate::receipt::LocalApplication;
    // A new-key live write holds a slot across its check and its insert (ER43 S1): the check is the reservation
    // counter's read-modify-write, so two writes racing for the last slot are ordered by it, and a slot the
    // required-sync path holds across its WAL sync is never taken. Released when this returns.
    let _transient = if slot_held || kv.max_store_entries == 0 || update.is_tombstone || overwrites_live(kv, update) {
        None
    } else {
        let ahead = kv.reserved_slots.fetch_add(1, Ordering::SeqCst);
        let reservation = SlotReservation { held: Arc::clone(&kv.reserved_slots) };
        if kv.live_count.load(Ordering::SeqCst) + ahead >= kv.max_store_entries {
            drop(reservation);
            if let Some(suppressed) = cap_warn_admit() {
                warn!(
                    key = %update.key,
                    cap = kv.max_store_entries,
                    suppressed,
                    "KV store live-entry cap reached; new live write dropped ({suppressed} more suppressed since the last warning)",
                );
            }
            // Dropped by the cap: nothing newer won, and the key may be absent entirely.
            return LocalApplication::Refused;
        }
        Some(reservation)
    };

    let ts           = update.timestamp;
    let is_tombstone = update.is_tombstone;
    let val = if is_tombstone { None } else { Some(update.value.clone()) };

    // Capture the old live timestamp inside the compute callback so there is no
    // TOCTOU window between reading the old entry and performing the CAS.
    let mut old_live: Option<(u64, u64)> = None; // (timestamp, value_hash) of an overwritten live entry
    // Why the incoming update did not win, when it did not. Captured inside the CAS closure, which
    // is the only place the losing comparison is visible; reset on every retry like `old_live`.
    let mut lost_to_newer = false;

    let changed = {
        let guard = kv.store.pin();
        let result = guard.compute(Arc::clone(&update.key), |existing| {
            old_live = None; // reset on each CAS retry
            lost_to_newer = false;
            match existing {
                None => Operation::Insert(StoreEntry { data: val.clone(), timestamp: ts }),
                Some((_, curr)) => {
                    if lww_wins(ts, is_tombstone, &val, curr) {
                        if curr.data.is_some() {
                            old_live = Some((curr.timestamp, entry_value_hash(&curr.data)));
                        }
                        Operation::Insert(StoreEntry { data: val.clone(), timestamp: ts })
                    } else {
                        // Already current (this exact operation, at its own stamp) or superseded
                        // by a different, newer value? Only the loser can tell them apart.
                        lost_to_newer = !(curr.timestamp == ts && curr.data == val);
                        Operation::Abort(())
                    }
                }
            }
        });
        matches!(result, papaya::Compute::Inserted(..) | papaya::Compute::Updated { .. })
    };

    if !changed {
        return if lost_to_newer { LocalApplication::Superseded } else { LocalApplication::AlreadyCurrent };
    }

    if changed {
        // Maintain the exact live-entry count for the cap. `old_live` is Some iff this winning CAS
        // overwrote a LIVE entry; the new entry is live iff `!is_tombstone`. Computed from the
        // post-CAS `old_live` (not inside the retry-able closure), so it is exact under concurrent
        // winning CASes (papaya serialises them; each thread's `old_live` reflects the state it
        // overwrote). fetch_add/sub are atomic regardless of ordering, so the count never drifts.
        match (!is_tombstone, old_live.is_some()) {
            (true, false) => { kv.live_count.fetch_add(1, Ordering::SeqCst); }
            (false, true) => { kv.live_count.fetch_sub(1, Ordering::SeqCst); }
            _ => {}
        }
        // Maintain the incremental XOR hash.
        let key_hash = hash_seed().hash_one(update.key.as_bytes());
        if let Some((old_ts, old_vh)) = old_live {
            kv.hash_acc.fetch_xor(key_hash ^ old_ts ^ old_vh, Ordering::Relaxed);
        }
        if !is_tombstone {
            kv.hash_acc.fetch_xor(key_hash ^ ts ^ entry_value_hash(&val), Ordering::Relaxed);
        }
        // (Group-roster generation is bumped AFTER the prefix-index reconcile below, not here.
        // A reader that observes the new gen rebuilds its roster from `prefix_index` — which is
        // only populated in the stripe-locked section below. Bumping here published the counter
        // *ahead* of the index it advertises, so a reader in that window rebuilt a stale roster
        // and dropped a just-joined member from group forwarding until the next membership
        // change — audit 2026-07-15.)
        // (Capability/requirement watchers use `prefix_watchers` below, not a
        // generation counter — a previous design held a `cap_generation` here
        // but it had no readers and was removed.)
        //
        // ── Secondary-structure reconcile (prefix index, cap_ns_index,
        //    peer_localities) ─────────────────────────────────────────────
        // The store CAS above is lock-free, so two winning writers to the
        // same key can reach this point in the opposite order of their
        // CASes. Deriving index maintenance from `update` (insert for data,
        // remove for tombstone) let the later-arriving thread undo the
        // earlier one's index op while the store kept the earlier value — a
        // live key permanently invisible to scan_prefix, unrepaired by
        // anti-entropy (M2 Run-18 finding; regression test:
        // `prefix_index_consistent_under_tombstone_insert_race`).
        //
        // Reconcile instead: under a per-key stripe lock, re-read the stored
        // entry and set membership in every secondary structure to match it.
        // Each winner's CAS happens-before its own lock section and lock
        // sections are totally ordered, so the LAST lock-holder reads a
        // store state that includes every winning CAS — the final index
        // state always matches the final store state.
        {
            let stripe = &kv.index_stripes[(key_hash as usize) % INDEX_STRIPES];
            let _stripe_guard = stripe.lock().unwrap_or_else(PoisonError::into_inner);
            let current_live: Option<Bytes> = kv.store.pin()
                .get(update.key.as_ref())
                .and_then(|e| e.data.clone());

            if current_live.is_some() {
                prefix_index_insert(&kv.prefix_index, Arc::clone(&update.key));
            } else {
                prefix_index_remove(&kv.prefix_index, &update.key);
            }

            if let Some(identity) = cap_ns_index_key(&update.key) {
                if current_live.is_some() {
                    index_bucket_insert(&kv.cap_ns_index, identity, Arc::clone(&update.key));
                } else {
                    index_bucket_remove(&kv.cap_ns_index, &identity, &update.key);
                }
            }
            if let Some(scope) = scope_index_key(&kv.scoped_prefixes, &update.key) {
                if current_live.is_some() {
                    index_bucket_insert(&kv.scope_index, Arc::clone(&scope), Arc::clone(&update.key));
                    // After the bucket insert, so a reader pruning this scope re-finds the key (scopes_under).
                    if let Some(prefix) = kv.scoped_prefixes.iter().find(|p| update.key.starts_with(p.as_ref())) {
                        index_bucket_insert(&kv.scope_roster, Arc::clone(prefix), scope);
                    }
                } else {
                    index_bucket_remove(&kv.scope_index, &scope, &update.key);
                }
            }

            // peer_localities cache from cap/{node_id}/locality/self entries.
            // Locality is treated as a capability for KV-path uniformity but is
            // also cached in decoded form so hot gossip-forwarding paths don't
            // re-decode per message. Decoded from the STORED value, not
            // `update.value`, so the cache reflects whichever write won.
            if let Some(rest) = update.key.strip_prefix("cap/")
                && let Some(node_id_str) = rest.strip_suffix("/locality/self")
                    && !node_id_str.contains('/')
                        && let Ok(node_id) = node_id_str.parse::<NodeId>() {
                            let guard = kv.peer_localities.pin();
                            match current_live.as_ref() {
                                None => { guard.remove(&node_id); }
                                Some(stored) => match LocalityPath::decode(stored) {
                                    Some(loc) => { guard.insert(node_id, loc); }
                                    None      => warn!(
                                        key = %update.key,
                                        "malformed LocalityPath — peer sent bytes under cap/*/locality/self that did not decode",
                                    ),
                                },
                            }
                        }
        }
        // Publish the group-roster generation ONLY now — after the prefix-index reconcile above,
        // so a reader that observes the new gen is guaranteed to see the grp/ membership it
        // rebuilds its roster from. Release pairs with Acquire in the cache readers (tasks.rs,
        // helpers.rs::cached_group_members_ctx).
        if update.key.starts_with("grp/") {
            kv.grp_generation.fetch_add(1, Ordering::Release);
        }
        let subs_guard = kv.subscriptions.pin();
        if let Some(tx) = subs_guard.get(&update.key) {
            if tx.is_closed() {
                subs_guard.compute(Arc::clone(&update.key), |existing| match existing {
                    Some((_, tx)) if tx.is_closed() => Operation::Remove,
                    _ => Operation::Abort(()),
                });
            } else {
                let notif = if is_tombstone { None } else { Some(update.value.clone()) };
                let _ = tx.send(notif);
            }
        }
        // Notify any prefix watchers whose registered prefix matches the changed key.
        // Closed senders are evicted lazily to avoid unbounded growth from churn.
        let prefix_guard = kv.prefix_watchers.pin();
        let mut to_evict: Vec<Arc<str>> = Vec::new();
        for (prefix, tx) in prefix_guard.iter() {
            if update.key.starts_with(prefix.as_ref()) {
                if tx.is_closed() {
                    to_evict.push(Arc::clone(prefix));
                } else {
                    tx.send_modify(|n| *n = n.wrapping_add(1));
                }
            }
        }
        for p in to_evict {
            prefix_guard.compute(p, |existing| match existing {
                Some((_, tx)) if tx.is_closed() => Operation::Remove,
                _ => Operation::Abort(()),
            });
        }
        // Notify per-subscriber predicate watchers. starts_with is the cheap
        // gate; predicate is run only when the prefix matches.
        let pred_guard = kv.prefix_predicate_watchers.pin();
        let mut pred_evict: Vec<u64> = Vec::new();
        for (id, w) in pred_guard.iter() {
            if w.tx.is_closed() {
                pred_evict.push(*id);
                continue;
            }
            if update.key.starts_with(w.prefix.as_ref()) && (w.predicate)(&update.key) {
                w.tx.send_modify(|n| *n = n.wrapping_add(1));
            }
        }
        for id in pred_evict {
            pred_guard.compute(id, |existing| match existing {
                Some((_, w)) if w.tx.is_closed() => Operation::Remove,
                _ => Operation::Abort(()),
            });
        }
        // Notify all in-flight set_with_min_acks waiters tracking this key
        // (concurrent same-key callers each hold their own tracker).
        if let Some(trackers) = kv.quorum_trackers.pin().get(&update.key) {
            // Hash once for the whole list, and only when someone is actually tracking
            // this key — the overwhelming majority of updates have no tracker.
            let content = crate::receipt::content_hash(
                update.key.as_ref(), update.value.as_ref(), update.is_tombstone,
            );
            for tracker in trackers.iter() {
                tracker.observe_update(update.sender, update.timestamp, update.nonce, content);
            }
        }
        #[cfg(feature = "metrics")]
        set_entry_gauges(kv);
    }
    LocalApplication::Applied
}

/// The tombstones the store holds: its slots less its live entries (`live_count`, exact). A map's length read beside
/// a concurrent write may be a slot ahead or behind, so this is exact only when the store is quiet — a figure, not a
/// bound.
pub fn tombstone_count(kv: &KvState) -> usize {
    kv.store.len().saturating_sub(kv.live_count.load(Ordering::SeqCst))
}

/// Set `gossip_store_entries` (live entries) and `gossip_store_tombstones` beside it. The entry gauge was the store's
/// slot count, tombstones included (engineering review 2026-11-26, §9, R27; `deprecations.md` §188).
#[cfg(feature = "metrics")]
pub fn set_entry_gauges(kv: &KvState) {
    metrics::gauge!("gossip_store_entries").set(kv.live_count.load(Ordering::SeqCst) as f64);
    metrics::gauge!("gossip_store_tombstones").set(tombstone_count(kv) as f64);
}

/// Returns all live (non-tombstone) key-value pairs whose key starts with `prefix`.
///
/// Uses the prefix index for O(|bucket|) access when `prefix` names a whole first path segment — it contains a
/// `/` ([`indexed_segment`]); a prefix with no `/` (`"grp"`, `""`) is a full O(|store|) scan, since the keys it
/// covers span many buckets (`grp/…`, `grpx/…`) and include keys with no `/`, which no bucket holds (ER16).
///
/// Exposed as a free function so modules that hold only `Arc<KvState>` (e.g. HTTP
/// handlers) can perform prefix scans without going through `GossipAgent`.
///
/// **In key order**, as is every scan here ([`scan_scope`], [`scopes_under`]): the store map iterates in its
/// per-process hasher's order, and a caller that writes while it walks a scan — the tally's withdrawal and collection,
/// a log's compaction, the shutdown sweep — would otherwise write in an order a recording replayed by another process
/// does not reproduce (#700's review, finding 2).
pub fn scan_kv_prefix(kv: &KvState, prefix: &str) -> Vec<(Arc<str>, Bytes)> {
    let mut out = scan_kv_prefix_unordered(kv, prefix);
    out.sort_unstable_by(|a, b| a.0.cmp(&b.0));
    out
}

/// [`scan_kv_prefix`] in the store's iteration order, which follows its per-process hasher.
fn scan_kv_prefix_unordered(kv: &KvState, prefix: &str) -> Vec<(Arc<str>, Bytes)> {
    let store_guard = kv.store.pin();
    let idx_guard   = kv.prefix_index.pin();
    if let Some(bucket) = indexed_segment(prefix).and_then(|seg| idx_guard.get(seg)) {
        bucket.pin().iter()
            .filter_map(|(key, _)| {
                if !key.starts_with(prefix) { return None; }
                let entry = store_guard.get(key.as_ref())?;
                let data  = entry.data.clone()?;
                Some((Arc::clone(key), data))
            })
            .collect()
    } else {
        store_guard.iter()
            .filter(|(k, v)| v.data.is_some() && k.starts_with(prefix))
            .map(|(k, v)| (Arc::clone(k), v.data.clone().expect("filtered by is_some above")))
            .collect()
    }
}

/// One tombstone-GC sweep: removes entries that are still tombstones whose HLC
/// *physical* time is older than `cutoff_wall_ms`. Returns the number of live
/// (non-tombstone) entries observed during the scan.
///
/// Store timestamps are packed HLC values (`(physical_ms << 16) | logical`,
/// see `crate::hlc`), while the cutoff is plain wall-clock milliseconds — the
/// comparison must unpack via [`crate::hlc::physical_ms`]. Comparing the packed
/// value directly never fires (packed ≈ 65 536 × ms), which silently disables
/// tombstone GC (M2 Run-21 finding).
pub fn sweep_stale_tombstones(
    store: &papaya::HashMap<Arc<str>, StoreEntry>,
    cutoff_wall_ms: u64,
) -> usize {
    let mut live: usize = 0;
    let guard = store.pin();
    let stale_keys: Vec<Arc<str>> = guard
        .iter()
        .filter(|(_, v)| {
            if v.data.is_some() { live += 1; }
            v.data.is_none() && crate::hlc::physical_ms(v.timestamp) < cutoff_wall_ms
        })
        .map(|(k, _)| Arc::clone(k))
        .collect();
    // Conditional remove: between collect and removal a live write can win the
    // CAS on this key; an unconditional remove() would delete it (same race
    // family as the M2 Run-18 prefix-index finding). Only remove the entry if
    // it is still a stale tombstone.
    for key in &stale_keys {
        guard.compute(Arc::clone(key), |existing| match existing {
            Some((_, e)) if e.data.is_none() && crate::hlc::physical_ms(e.timestamp) < cutoff_wall_ms =>
                papaya::Operation::Remove,
            _ => papaya::Operation::Abort(()),
        });
    }
    live
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::framing::GossipUpdate;
    use bytes::Bytes;

    /// The check-then-subscribe window (engineering review ER8's review; the plan's §14 question): a subscriber
    /// reads the live sender, the last other receiver drops, a write under the prefix evicts the now-closed
    /// sender, and the subscriber then subscribes to the evicted sender — which no write notifies again. A live
    /// log subscription re-opened by a reconnecting client on a busy stream meets exactly this.
    #[test]
    fn a_prefix_subscriber_racing_an_eviction_is_still_notified() {
        // `'static` so the hook (a `Box<dyn FnOnce()>`) can write to it.
        let kv: &'static KvState = Box::leak(Box::new(KvState::new(0)));
        let hlc: &'static crate::hlc::Hlc = Box::leak(Box::new(crate::hlc::Hlc::new()));
        let id = crate::node_id::NodeId::new("127.0.0.1", 1).unwrap();
        let write = move |key: &str| {
            apply_and_notify(kv, &crate::framing::make_gossip_update(&id, 60, Arc::from(key), Bytes::from_static(b"v"), false, hlc));
        };
        let other = subscribe_prefix_watch(kv, Arc::from("log/s/"));
        let write_in_hook = write.clone();
        BEFORE_PREFIX_SUBSCRIBE.with(|h| *h.borrow_mut() = Some(Box::new(move || {
            drop(other);                  // the last other receiver goes: the sender is closed
            write_in_hook("log/s/evict"); // and a write under the prefix evicts it
        })));
        let mut rx = subscribe_prefix_watch(kv, Arc::from("log/s/"));
        assert!(BEFORE_PREFIX_SUBSCRIBE.with(|h| h.borrow().is_none()), "the hook ran: the interleaving was forced");
        rx.mark_unchanged();
        write("log/s/next");
        assert!(rx.has_changed().unwrap_or(false), "a write under the prefix after the subscribe must notify it");
        let registered = kv.prefix_watchers.pin().get("log/s/").map(|tx| tx.receiver_count());
        assert_eq!(registered, Some(1), "the subscriber's receiver is on the registered sender");
    }

    /// ER16 (R8-02): a prefix with no `/` is not a first segment. `"grp"` must see `grp/a`, `grpx/b` (another
    /// bucket of the index) and the slash-less keys `grp` and `grpz` (in no bucket) — before the fix it read the
    /// `grp` bucket alone. A `/`-bearing prefix still reads its one bucket, and the empty prefix reads everything.
    #[test]
    fn a_slashless_prefix_scan_sees_every_key_under_it() {
        let kv = KvState::new(0);
        let hlc = crate::hlc::Hlc::new();
        let id = crate::node_id::NodeId::new("127.0.0.1", 1).unwrap();
        let keys = ["grp/a", "grpx/b", "grp", "grpz", "/lead", "other/c"];
        for key in keys {
            apply_and_notify(&kv, &crate::framing::make_gossip_update(&id, 60, Arc::from(key), Bytes::from_static(b"v"), false, &hlc));
        }
        let scan = |prefix: &str| scan_kv_prefix(&kv, prefix).into_iter().map(|(k, _)| k.to_string()).collect::<Vec<_>>();
        assert_eq!(scan("grp"), ["grp", "grp/a", "grpx/b", "grpz"], "a slash-less prefix spans buckets and unindexed keys");
        assert_eq!(scan("grp/"), ["grp/a"]);
        assert_eq!(scan("gr"), ["grp", "grp/a", "grpx/b", "grpz"]);
        assert_eq!(scan("").len(), keys.len(), "the empty prefix is every live key, the one under `/` included");
        assert_eq!(scan("/"), ["/lead"]);
    }

    /// ER17 (R8-06): re-applying the identical tombstone — the anti-entropy re-send of a divergent bucket's
    /// tombstones, every round — is `AlreadyCurrent` and wakes no watcher. Before the fix an equal-stamp
    /// tombstone always won, so it reported `Applied` and bumped every prefix watcher over the key each round.
    /// **The pin this moves** (`docs/design/contracts-receipts.md` §8): an identical tombstone's local-application
    /// receipt was `Applied`; it is `AlreadyCurrent`, as an identical data write's has been since 2026-09-15.
    /// Controls: an equal-stamp tombstone over live data still wins (deletes are never resurrected), and an
    /// equal-stamp data write still loses to the tombstone.
    #[test]
    fn an_identical_tombstone_is_already_current_and_wakes_no_watcher() {
        use crate::receipt::LocalApplication;
        let kv = KvState::new(0);
        let id = crate::node_id::NodeId::new("127.0.0.1", 1).unwrap();
        let at = |key: &str, tomb: bool, ts: u64| crate::framing::make_gossip_update_stamped(
            &id, 60, Arc::from(key), if tomb { Bytes::new() } else { Bytes::from_static(b"v") }, tomb, ts);
        assert_eq!(apply_and_notify_reporting(&kv, &at("app/k", false, 10)), LocalApplication::Applied);
        let mut rx = subscribe_prefix_watch(&kv, Arc::from("app/"));
        assert_eq!(apply_and_notify_reporting(&kv, &at("app/k", true, 10)), LocalApplication::Applied,
            "control: an equal-stamp tombstone over live data wins");
        assert!(rx.has_changed().unwrap());
        rx.mark_unchanged();
        assert_eq!(apply_and_notify_reporting(&kv, &at("app/k", true, 10)), LocalApplication::AlreadyCurrent,
            "the identical tombstone again: nothing changed");
        assert!(!rx.has_changed().unwrap(), "an identical tombstone must not wake a prefix watcher");
        assert_eq!(apply_and_notify_reporting(&kv, &at("app/k", false, 10)), LocalApplication::Superseded,
            "control: an equal-stamp data write never resurrects the delete");
        assert_eq!(apply_and_notify_reporting(&kv, &at("app/k", true, 9)), LocalApplication::Superseded);
        assert_eq!(apply_and_notify_reporting(&kv, &at("app/k", true, 11)), LocalApplication::Applied,
            "a newer tombstone is a new change");
        // The store-level rule the WAL merge and replay share (`persistence::sync_entry_wins`).
        let held = StoreEntry { data: None, timestamp: 11 };
        assert!(!lww_wins(11, true, &None, &held), "an identical tombstone does not replace the held one");
    }

    /// ER8-F1: the per-key form of the window above. A subscriber reads the live sender for `k`, the last other
    /// receiver drops, a write of `k` evicts the now-closed sender (`apply_and_notify`'s conditional remove), and
    /// the subscriber then subscribes to the evicted sender — which no later write of `k` reaches.
    #[test]
    fn a_key_subscriber_racing_an_eviction_is_still_notified() {
        let kv: &'static KvState = Box::leak(Box::new(KvState::new(0)));
        let hlc: &'static crate::hlc::Hlc = Box::leak(Box::new(crate::hlc::Hlc::new()));
        let id = crate::node_id::NodeId::new("127.0.0.1", 1).unwrap();
        let write = move |key: &str, v: &'static [u8]| {
            apply_and_notify(kv, &crate::framing::make_gossip_update(&id, 60, Arc::from(key), Bytes::from_static(v), false, hlc));
        };
        let other = subscribe_key_watch(kv, Arc::from("app/k"));
        let write_in_hook = write.clone();
        BEFORE_KEY_SUBSCRIBE.with(|h| *h.borrow_mut() = Some(Box::new(move || {
            drop(other);                     // the last other receiver goes: the sender is closed
            write_in_hook("app/k", b"evict"); // and a write of the key evicts it
        })));
        let mut rx = subscribe_key_watch(kv, Arc::from("app/k"));
        assert!(BEFORE_KEY_SUBSCRIBE.with(|h| h.borrow().is_none()), "the hook ran: the interleaving was forced");
        rx.mark_unchanged();
        write("app/k", b"next");
        assert!(rx.has_changed().unwrap_or(false), "a write of the key after the subscribe must notify it");
        assert_eq!(rx.borrow().as_deref(), Some(&b"next"[..]));
        let registered = kv.subscriptions.pin().get("app/k").map(|tx| tx.receiver_count());
        assert_eq!(registered, Some(1), "the subscriber's receiver is on the registered sender");
    }

    /// ER8-F1, the first value's window: a new sender's value is read from the store before the sender is
    /// registered, and a write landing in between finds no sender to tell — the receiver held the older value, with
    /// no change to wake it, until the key's next write.
    #[test]
    fn a_write_before_a_new_key_sender_is_registered_is_its_value() {
        let kv: &'static KvState = Box::leak(Box::new(KvState::new(0)));
        let hlc: &'static crate::hlc::Hlc = Box::leak(Box::new(crate::hlc::Hlc::new()));
        let id = crate::node_id::NodeId::new("127.0.0.1", 1).unwrap();
        let write = move |key: &str, v: &'static [u8]| {
            apply_and_notify(kv, &crate::framing::make_gossip_update(&id, 60, Arc::from(key), Bytes::from_static(v), false, hlc));
        };
        write("app/k", b"old");
        BEFORE_KEY_INSERT.with(|h| *h.borrow_mut() = Some(Box::new(move || write("app/k", b"new"))));
        let rx = subscribe_key_watch(kv, Arc::from("app/k"));
        assert!(BEFORE_KEY_INSERT.with(|h| h.borrow().is_none()), "the hook ran: the interleaving was forced");
        assert_eq!(rx.borrow().as_deref(), Some(&b"new"[..]), "the receiver holds the store's value, not the one read before");
    }

    #[test]
    fn tombstone_gc_sweep_unpacks_hlc_timestamps() {
        let store: papaya::HashMap<Arc<str>, StoreEntry> = papaya::HashMap::new();
        let now_ms = std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .unwrap()
            .as_millis() as u64;
        let pack = |ms: u64| ms << 16;

        let guard = store.pin();
        guard.insert("stale-tomb".into(), StoreEntry { data: None, timestamp: pack(now_ms - 3_600_000) });
        guard.insert("fresh-tomb".into(), StoreEntry { data: None, timestamp: pack(now_ms) });
        guard.insert("live".into(), StoreEntry { data: Some(Bytes::from_static(b"v")), timestamp: pack(now_ms - 3_600_000) });
        drop(guard);

        let live = sweep_stale_tombstones(&store, now_ms - 60_000);

        let guard = store.pin();
        assert!(guard.get("stale-tomb").is_none(), "hour-old tombstone must be collected");
        assert!(guard.get("fresh-tomb").is_some(), "tombstone inside the window must survive");
        assert!(guard.get("live").is_some(), "live entries are never time-evicted regardless of age");
        assert_eq!(live, 1, "sweep reports the live-entry count");
    }

    /// #642's review round 5, finding 1: listing one registered prefix's scopes visits that prefix's scopes,
    /// not every scope of every prefix.
    #[test]
    fn scopes_under_a_registered_prefix_visits_only_its_own_scopes() {
        let kv = KvState::with_scoped_prefixes(0, &["consensus/life/", "sys/ae-tally/"]);
        let put = |key: String, ts: u64, tomb: bool| {
            apply_and_notify(&kv, &GossipUpdate {
                sender: 0, key: Arc::from(key.as_str()),
                value: if tomb { Bytes::new() } else { Bytes::from_static(b"v") },
                timestamp: ts, nonce: ts, ttl: 1, is_tombstone: tomb,
            });
        };
        let mut ts = 1 << 20;
        for slot in 0..2_000 {
            ts += 1;
            put(format!("consensus/life/slot-{slot}/r/1"), ts, false);
        }
        for node in 0..3 {
            ts += 1;
            put(format!("sys/ae-tally/node-{node}/hb"), ts, false);
        }
        let (nodes, visited) = scopes_under_visiting(&kv, "sys/ae-tally/");
        assert_eq!(nodes.len(), 3);
        assert!(visited <= 3, "visited {visited} index entries for three tally nodes");
        // A scope that empties is pruned by the next reader, and comes back with its next key.
        ts += 1;
        put("sys/ae-tally/node-0/hb".into(), ts, true);
        assert_eq!(scopes_under(&kv, "sys/ae-tally/").len(), 2);
        assert_eq!(scopes_under_visiting(&kv, "sys/ae-tally/").1, 2, "pruned");
        ts += 1;
        put("sys/ae-tally/node-0/hb".into(), ts, false);
        assert_eq!(scopes_under(&kv, "sys/ae-tally/").len(), 3);
        assert_eq!(scopes_under(&kv, "consensus/life/").len(), 2_000);
    }

    /// #700's review, finding 2: the store map iterates in its per-process hasher's order, and periodic writers
    /// (`withdraw_aged_entries`, `collect_residue`, `compact_log`) write in the order a scan returns — so in store order
    /// a recording replayed by another process diverged wherever two such writes fell in one pass. Every scan returns
    /// its keys sorted. Twenty keys in a random order come back sorted with probability 1/20!.
    #[test]
    fn every_scan_returns_its_keys_in_order() {
        let kv = KvState::with_scoped_prefixes(0, &["sys/ae-tally/"]);
        let mut ts = 1 << 20;
        let mut put = |key: String| {
            ts += 1;
            apply_and_notify(&kv, &GossipUpdate {
                sender: 0, key: Arc::from(key.as_str()), value: Bytes::from_static(b"v"),
                timestamp: ts, nonce: ts, ttl: 1, is_tombstone: false,
            });
        };
        for i in [17, 3, 11, 0, 19, 8, 5, 14, 1, 12, 6, 18, 2, 9, 15, 4, 13, 7, 16, 10] {
            put(format!("log/s/{i:04x}"));
            put(format!("sys/ae-tally/node-{i:02}/hb"));
            put(format!("sys/ae-tally/node-07/c/k{i:02}"));
        }
        let sorted = |v: &[Arc<str>]| v.windows(2).all(|w| w[0] <= w[1]);
        let keys = |v: Vec<(Arc<str>, Bytes)>| v.into_iter().map(|(k, _)| k).collect::<Vec<_>>();
        let by_prefix = keys(scan_kv_prefix(&kv, "log/s/"));
        assert_eq!(by_prefix.len(), 20);
        assert!(sorted(&by_prefix), "scan_kv_prefix: {by_prefix:?}");
        let unindexed = keys(scan_kv_prefix(&kv, "sys/ae-tally/node-07/c/"));
        assert!(sorted(&unindexed), "scan_kv_prefix over the store: {unindexed:?}");
        let scope = keys(scan_scope(&kv, "sys/ae-tally/node-07"));
        assert!(scope.len() > 1 && sorted(&scope), "scan_scope: {scope:?}");
        let scopes = scopes_under(&kv, "sys/ae-tally/");
        assert_eq!(scopes.len(), 20);
        assert!(sorted(&scopes), "scopes_under: {scopes:?}");
    }

    #[test]
    fn lww_newer_wins() {
        let store: papaya::HashMap<Arc<str>, StoreEntry> = papaya::HashMap::new();
        apply_to_store(&store, &GossipUpdate {
            sender: 0, key: "k".into(),
            value: Bytes::from_static(b"old"),
            timestamp: 100, nonce: 1, ttl: 1, is_tombstone: false,
        });
        apply_to_store(&store, &GossipUpdate {
            sender: 0, key: "k".into(),
            value: Bytes::from_static(b"new"),
            timestamp: 200, nonce: 2, ttl: 1, is_tombstone: false,
        });
        assert_eq!(store.pin().get("k").unwrap().data, Some(Bytes::from_static(b"new")));
    }

    // Analysis Run 27 falsification probe (Semantic Correctness): equal-timestamp LWW must converge
    // — two concurrent writes with the SAME packed HLC timestamp must resolve to the SAME value on
    // every node regardless of apply order (the deterministic byte-comparison tiebreak), and a
    // tie against a tombstone must not resurrect data.
    #[test]
    fn lww_equal_timestamp_converges_regardless_of_order() {
        let mk = |val: &'static [u8]| GossipUpdate {
            sender: 0, key: "k".into(), value: Bytes::from_static(val),
            timestamp: 500, nonce: 1, ttl: 1, is_tombstone: false,
        };
        // Node 1 applies A then B; node 2 applies B then A — both at ts 500.
        let n1: papaya::HashMap<Arc<str>, StoreEntry> = papaya::HashMap::new();
        apply_to_store(&n1, &mk(b"aaa")); apply_to_store(&n1, &mk(b"bbb"));
        let n2: papaya::HashMap<Arc<str>, StoreEntry> = papaya::HashMap::new();
        apply_to_store(&n2, &mk(b"bbb")); apply_to_store(&n2, &mk(b"aaa"));
        assert_eq!(n1.pin().get("k").unwrap().data, n2.pin().get("k").unwrap().data,
            "equal-timestamp writes converge to the same value on both nodes");
        assert_eq!(n1.pin().get("k").unwrap().data, Some(Bytes::from_static(b"bbb")),
            "higher bytes win the deterministic tiebreak");

        // A tombstone at the same ts as live data: data must not resurrect.
        let s: papaya::HashMap<Arc<str>, StoreEntry> = papaya::HashMap::new();
        apply_to_store(&s, &GossipUpdate { sender: 0, key: "t".into(), value: Bytes::from_static(b"zzz"), timestamp: 500, nonce: 2, ttl: 1, is_tombstone: true });
        apply_to_store(&s, &GossipUpdate { sender: 0, key: "t".into(), value: Bytes::from_static(b"zzz"), timestamp: 500, nonce: 3, ttl: 1, is_tombstone: false });
        assert!(s.pin().get("t").unwrap().data.is_none(), "data must not resurrect over an equal-ts tombstone");
    }

    #[test]
    fn lww_stale_ignored() {
        let store: papaya::HashMap<Arc<str>, StoreEntry> = papaya::HashMap::new();
        apply_to_store(&store, &GossipUpdate {
            sender: 0, key: "k".into(),
            value: Bytes::from_static(b"new"),
            timestamp: 200, nonce: 1, ttl: 1, is_tombstone: false,
        });
        apply_to_store(&store, &GossipUpdate {
            sender: 0, key: "k".into(),
            value: Bytes::from_static(b"old"),
            timestamp: 100, nonce: 2, ttl: 1, is_tombstone: false,
        });
        assert_eq!(store.pin().get("k").unwrap().data, Some(Bytes::from_static(b"new")));
    }

    #[test]
    fn lww_tombstone_wins_tie() {
        let store: papaya::HashMap<Arc<str>, StoreEntry> = papaya::HashMap::new();
        apply_to_store(&store, &GossipUpdate {
            sender: 0, key: "k".into(),
            value: Bytes::from_static(b"v"),
            timestamp: 100, nonce: 1, ttl: 1, is_tombstone: false,
        });
        apply_to_store(&store, &GossipUpdate {
            sender: 0, key: "k".into(),
            value: Bytes::new(),
            timestamp: 100, nonce: 2, ttl: 1, is_tombstone: true,
        });
        assert_eq!(store.pin().get("k").unwrap().data, None, "tombstone must win equal-timestamp tie");
    }

    #[test]
    fn lww_equal_timestamp_concurrent_data_converges() {
        // Regression test for the M2 Run-16 probe finding: two writers, same
        // key, identical HLC timestamps (possible: same wall ms, logical 0, no
        // prior observation), different values, applied in opposite orders on
        // two nodes. Before the `lww_wins` data-vs-data tiebreak, each node
        // kept its first-applied value — permanent divergence, invisible to
        // anti-entropy because the digest hashes (key, timestamp) only.
        let w_a = GossipUpdate {
            sender: 1, key: "k".into(), value: Bytes::from_static(b"from-a"),
            timestamp: 100, nonce: 1, ttl: 1, is_tombstone: false,
        };
        let w_b = GossipUpdate {
            sender: 2, key: "k".into(), value: Bytes::from_static(b"from-b"),
            timestamp: 100, nonce: 2, ttl: 1, is_tombstone: false,
        };
        let node1: papaya::HashMap<Arc<str>, StoreEntry> = papaya::HashMap::new();
        let node2: papaya::HashMap<Arc<str>, StoreEntry> = papaya::HashMap::new();
        apply_to_store(&node1, &w_a); apply_to_store(&node1, &w_b);
        apply_to_store(&node2, &w_b); apply_to_store(&node2, &w_a);
        let v1 = node1.pin().get("k").unwrap().data.clone();
        let v2 = node2.pin().get("k").unwrap().data.clone();
        assert_eq!(v1, v2, "both nodes must agree regardless of apply order");
        assert_eq!(
            v1, Some(Bytes::from_static(b"from-b")),
            "tiebreak is deterministic: lexicographically greater value wins",
        );
        // The digests agree too — and now agree on the same underlying value.
        assert_eq!(store_hash(&node1), store_hash(&node2));
    }

    #[test]
    fn lww_data_does_not_resurrect_after_tombstone_tie() {
        let store: papaya::HashMap<Arc<str>, StoreEntry> = papaya::HashMap::new();
        apply_to_store(&store, &GossipUpdate {
            sender: 0, key: "k".into(),
            value: Bytes::new(),
            timestamp: 100, nonce: 1, ttl: 1, is_tombstone: true,
        });
        apply_to_store(&store, &GossipUpdate {
            sender: 0, key: "k".into(),
            value: Bytes::from_static(b"v"),
            timestamp: 100, nonce: 2, ttl: 1, is_tombstone: false,
        });
        assert_eq!(store.pin().get("k").unwrap().data, None, "same-timestamp data must not resurrect tombstone");
    }

    /// Regression gate for the M2 Run-18 finding (dim 9).
    ///
    /// `apply_and_notify` used to maintain the prefix index *after* the store
    /// CAS, derived from the update being applied. If a tombstone (lower ts)
    /// and a live insert (higher ts) raced on the same key, both CAS'd in ts
    /// order, but the tombstone thread's `prefix_index_remove` could land
    /// after the insert thread's `prefix_index_insert` — the store held a
    /// live key the index had lost, `scan_prefix` silently missed it, and
    /// anti-entropy never repaired it (re-applying the same (key, ts) loses
    /// LWW and never touches the index). Reproduced at 86 of 100 000 racing
    /// rounds on 2026-06-11 (Apple Silicon).
    ///
    /// Fixed by the stripe-locked reconcile in `apply_and_notify`: index
    /// membership is re-derived from the stored entry under
    /// `KvStore::index_stripes`, so the final index state always matches the
    /// final store state.
    #[test]
    fn prefix_index_consistent_under_tombstone_insert_race() {
        use std::sync::Barrier;
        let kv = KvState::new(0);
        let rounds: u64 = 100_000;
        let keys: Vec<Arc<str>> =
            (0..rounds).map(|i| Arc::from(format!("race/k{i}").as_str())).collect();
        let barrier = Barrier::new(2);
        std::thread::scope(|s| {
            s.spawn(|| {
                for (i, key) in keys.iter().enumerate() {
                    barrier.wait();
                    apply_and_notify(&kv, &GossipUpdate {
                        sender: 1, key: Arc::clone(key), value: Bytes::new(),
                        timestamp: 100, nonce: 2 * i as u64 + 1, ttl: 1, is_tombstone: true,
                    });
                }
            });
            s.spawn(|| {
                for (i, key) in keys.iter().enumerate() {
                    barrier.wait();
                    apply_and_notify(&kv, &GossipUpdate {
                        sender: 2, key: Arc::clone(key), value: Bytes::from_static(b"v"),
                        timestamp: 200, nonce: 2 * i as u64 + 2, ttl: 1, is_tombstone: false,
                    });
                }
            });
        });
        // The live write (ts 200) beats the tombstone (ts 100) in either CAS
        // order, so every key must be live in the store…
        let store_guard = kv.store.pin();
        let idx_guard = kv.prefix_index.pin();
        let bucket = idx_guard.get("race").expect("race bucket exists");
        let bucket_guard = bucket.pin();
        let mut lost = Vec::new();
        for key in &keys {
            assert!(
                store_guard.get(key.as_ref()).is_some_and(|e| e.data.is_some()),
                "store must converge to the live ts-200 write for {key}"
            );
            // …and every live key must still be visible to scan_prefix.
            if !bucket_guard.contains_key(key.as_ref()) {
                lost.push(Arc::clone(key));
            }
        }
        assert!(
            lost.is_empty(),
            "{} of {rounds} live keys lost from the prefix index by the \
             tombstone/insert index race (first: {})",
            lost.len(), lost[0],
        );
    }

    /// M2 Run-19 perf probe: the Run-18 stripe-locked index reconcile added a
    /// mutex acquisition + store re-read to every winning write. This smoke
    /// bounds the cost: single-thread distinct-key throughput and 8-thread
    /// worst-case stripe contention (64 hot keys) must both stay far above
    /// any realistic gossip ingest rate. Run explicitly:
    /// `cargo test --release --lib -- --ignored apply_and_notify_throughput_smoke --nocapture`
    // Audit 2026-07-15 pass 2: the `max_store_entries` cap is defined over LIVE entries (config
    // contract). The old gate used `store.len()` (which counts tombstone slots) and did not exempt
    // overwrites of existing keys — two silent-divergence bugs.
    #[test]
    fn regression_cap_admits_overwrite_of_live_key_at_capacity() {
        // Store full of live keys; a strictly-newer overwrite of an existing key must apply — it
        // does not grow the live set. Dropping it would freeze a stale value that anti-entropy
        // re-applies-then-re-drops every round → permanent silent divergence.
        let kv = KvState::new(2);
        apply_and_notify(&kv, &GossipUpdate { sender: 1, key: "k1".into(), value: Bytes::from_static(b"old"), timestamp: 10, nonce: 1, ttl: 1, is_tombstone: false });
        apply_and_notify(&kv, &GossipUpdate { sender: 1, key: "k2".into(), value: Bytes::from_static(b"v2"),  timestamp: 10, nonce: 2, ttl: 1, is_tombstone: false });
        assert_eq!(kv.live_count.load(Ordering::Relaxed), 2);
        // At cap (2/2). Overwrite k1 with a newer value — must NOT be dropped.
        apply_and_notify(&kv, &GossipUpdate { sender: 1, key: "k1".into(), value: Bytes::from_static(b"new"), timestamp: 20, nonce: 3, ttl: 1, is_tombstone: false });
        let got = kv.store.pin().get("k1").map(|e| (e.timestamp, e.data.clone()));
        assert_eq!(got, Some((20, Some(Bytes::from_static(b"new")))), "overwrite at cap must apply (no live growth)");
        assert_eq!(kv.live_count.load(Ordering::Relaxed), 2, "overwrite must not change the live count");
    }

    #[test]
    fn regression_cap_counts_live_not_tombstones() {
        // A store whose slots are all tombstones has ZERO live entries and must accept a new live
        // write — tombstones must not wedge the live cap (they only ever reduce the live count).
        let kv = KvState::new(2);
        // Two live keys, then tombstone both → 2 tombstone slots, 0 live.
        apply_and_notify(&kv, &GossipUpdate { sender: 1, key: "a".into(), value: Bytes::from_static(b"x"), timestamp: 10, nonce: 1, ttl: 1, is_tombstone: false });
        apply_and_notify(&kv, &GossipUpdate { sender: 1, key: "b".into(), value: Bytes::from_static(b"x"), timestamp: 10, nonce: 2, ttl: 1, is_tombstone: false });
        apply_and_notify(&kv, &GossipUpdate { sender: 1, key: "a".into(), value: Bytes::from_static(b""), timestamp: 20, nonce: 3, ttl: 1, is_tombstone: true });
        apply_and_notify(&kv, &GossipUpdate { sender: 1, key: "b".into(), value: Bytes::from_static(b""), timestamp: 20, nonce: 4, ttl: 1, is_tombstone: true });
        assert_eq!(kv.live_count.load(Ordering::Relaxed), 0, "tombstones are not live");
        assert!(kv.store.len() >= 2, "tombstone slots still occupy the map");
        // A brand-new live key must be accepted (0 live < cap 2), not wedged by the tombstone slots.
        apply_and_notify(&kv, &GossipUpdate { sender: 1, key: "c".into(), value: Bytes::from_static(b"live"), timestamp: 30, nonce: 5, ttl: 1, is_tombstone: false });
        assert_eq!(kv.store.pin().get("c").and_then(|e| e.data.clone()), Some(Bytes::from_static(b"live")),
            "a live write must be accepted when 0 live entries exist");
        assert_eq!(kv.live_count.load(Ordering::Relaxed), 1);
    }

    #[test]
    fn regression_cap_rejects_genuinely_new_live_key_over_cap() {
        // The cap must still bind: a brand-new live key beyond the live cap is dropped.
        let kv = KvState::new(1);
        apply_and_notify(&kv, &GossipUpdate { sender: 1, key: "k1".into(), value: Bytes::from_static(b"v"), timestamp: 10, nonce: 1, ttl: 1, is_tombstone: false });
        apply_and_notify(&kv, &GossipUpdate { sender: 1, key: "k2".into(), value: Bytes::from_static(b"v"), timestamp: 10, nonce: 2, ttl: 1, is_tombstone: false });
        assert!(kv.store.pin().get("k2").is_none(), "new live key beyond cap must be dropped");
        assert_eq!(kv.live_count.load(Ordering::Relaxed), 1);
    }

    #[test]
    #[ignore = "perf smoke; run explicitly with --release --ignored --nocapture"]
    fn apply_and_notify_throughput_smoke() {
        let kv = KvState::new(0);

        let n = 200_000u64;
        let keys: Vec<Arc<str>> =
            (0..n).map(|i| Arc::from(format!("perf/k{i}").as_str())).collect();
        let t0 = std::time::Instant::now();
        for (i, k) in keys.iter().enumerate() {
            apply_and_notify(&kv, &GossipUpdate {
                sender: 1, key: Arc::clone(k), value: Bytes::from_static(b"v"),
                timestamp: 100, nonce: i as u64 + 1, ttl: 1, is_tombstone: false,
            });
        }
        let single = n as f64 / t0.elapsed().as_secs_f64();

        // Worst-case contention: 8 threads, 64 hot keys, strictly rising
        // timestamps so every write wins its CAS and runs the reconcile.
        let m = 100_000u64;
        let hot: Vec<Arc<str>> =
            (0..64).map(|i| Arc::from(format!("hot/k{i}").as_str())).collect();
        let ts_base = AtomicU64::new(1_000);
        let t1 = std::time::Instant::now();
        std::thread::scope(|s| {
            for _ in 0..8 {
                s.spawn(|| {
                    for j in 0..m {
                        let ts = ts_base.fetch_add(1, Ordering::Relaxed);
                        let k = &hot[(j as usize) % hot.len()];
                        apply_and_notify(&kv, &GossipUpdate {
                            sender: 1, key: Arc::clone(k), value: Bytes::from_static(b"v"),
                            timestamp: ts, nonce: ts, ttl: 1, is_tombstone: false,
                        });
                    }
                });
            }
        });
        let contended = (8 * m) as f64 / t1.elapsed().as_secs_f64();

        eprintln!(
            "apply_and_notify: {single:.0}/s single-thread distinct keys; \
             {contended:.0}/s 8-thread 64-hot-key contention"
        );
        assert!(single > 100_000.0, "single-thread throughput {single:.0}/s below floor");
        assert!(contended > 100_000.0, "contended throughput {contended:.0}/s below floor");
    }

    /// The Merkle digest (v12 anti-entropy) must (a) fold via XOR to the same value
    /// as the incremental `store_hash` accumulator, and (b) localise a single-key
    /// divergence to exactly that key's bucket — the property that makes the
    /// responder's delta `O(divergence)`.
    #[test]
    fn bucket_digest_folds_to_store_hash_and_localises_divergence() {
        let mk = |skip_ts: Option<u64>| {
            let kv = KvState::new(0);
            for i in 0..500u64 {
                let ts = match skip_ts {
                    Some(j) if i == j => 9_999,
                    _ => 100 + i,
                };
                apply_and_notify(&kv, &GossipUpdate {
                    sender: 1, key: Arc::from(format!("k/{i}").as_str()),
                    value: Bytes::from_static(b"v"), timestamp: ts,
                    nonce: i + 1, ttl: 1, is_tombstone: false,
                });
            }
            kv
        };
        let kv = mk(None);
        let digest = store_bucket_hashes(&kv);
        assert_eq!(digest.len(), ANTI_ENTROPY_BUCKETS);
        let folded = digest.iter().fold(0u64, |a, b| a ^ b);
        assert_eq!(folded, store_hash_acc(&kv.hash_acc),
            "bucket digest must XOR-fold to the store hash accumulator");

        // Identical store except key k/250 is newer ⇒ exactly its bucket differs.
        let kv2 = mk(Some(250));
        let digest2 = store_bucket_hashes(&kv2);
        let differing: Vec<usize> =
            (0..ANTI_ENTROPY_BUCKETS).filter(|&b| digest[b] != digest2[b]).collect();
        assert_eq!(differing, vec![bucket_for_key("k/250")],
            "exactly the divergent key's bucket must differ");
    }

    /// Tombstones are excluded from the digest (same convention as `store_hash`),
    /// so a store holding only tombstones digests to all-zero.
    #[test]
    fn bucket_digest_excludes_tombstones() {
        let kv = KvState::new(0);
        apply_and_notify(&kv, &GossipUpdate {
            sender: 1, key: Arc::from("a"), value: Bytes::from_static(b"v"),
            timestamp: 100, nonce: 1, ttl: 1, is_tombstone: false });
        apply_and_notify(&kv, &GossipUpdate {
            sender: 1, key: Arc::from("a"), value: Bytes::new(),
            timestamp: 200, nonce: 2, ttl: 1, is_tombstone: true });
        assert!(store_bucket_hashes(&kv).iter().all(|&b| b == 0),
            "a tombstone-only store yields an all-zero digest");
    }

    /// Regression (audit 2026-07-15): the anti-entropy digest must reflect the VALUE, not just
    /// `(key, timestamp)`. Two nodes holding the same key at the same HLC but different values
    /// (reachable — see the module doc) used to digest identically, so the equal-digest fast-path
    /// certified a permanent value-only divergence as "converged" and never repaired it.
    #[test]
    fn regression_anti_entropy_digest_reflects_value() {
        let a = KvState::new(0);
        let b = KvState::new(0);
        apply_and_notify(&a, &GossipUpdate { sender: 1, key: Arc::from("k"),
            value: Bytes::from_static(b"aaa"), timestamp: 500, nonce: 1, ttl: 1, is_tombstone: false });
        apply_and_notify(&b, &GossipUpdate { sender: 2, key: Arc::from("k"),
            value: Bytes::from_static(b"bbb"), timestamp: 500, nonce: 1, ttl: 1, is_tombstone: false });
        assert_ne!(store_bucket_hashes(&a), store_bucket_hashes(&b),
            "value-divergent stores must NOT share a digest — else anti-entropy never repairs them");
    }

    /// Regression (audit 2026-07-15): with the value folded in, the incremental accumulator must
    /// still equal a full recompute across set / overwrite / tombstone — i.e. the XOR-OUT on
    /// overwrite/delete must use the OLD value's hash, not just its timestamp.
    #[test]
    fn regression_incremental_digest_matches_recompute_with_value() {
        let kv = KvState::new(0);
        let up = |k: &str, v: &[u8], ts: u64, n: u64, tomb: bool| GossipUpdate {
            sender: 1, key: Arc::from(k), value: Bytes::copy_from_slice(v),
            timestamp: ts, nonce: n, ttl: 1, is_tombstone: tomb };
        apply_and_notify(&kv, &up("x", b"one", 10, 1, false));
        apply_and_notify(&kv, &up("y", b"yy",  10, 2, false));
        apply_and_notify(&kv, &up("x", b"two", 20, 3, false)); // overwrite → XOR out old value
        apply_and_notify(&kv, &up("y", b"",    30, 4, true));  // tombstone → XOR out old value
        let folded = store_bucket_hashes(&kv).iter().fold(0u64, |a, b| a ^ b);
        assert_eq!(folded, store_hash_acc(&kv.hash_acc),
            "incremental accumulator must equal a full recompute after overwrite + delete");
    }

    /// Regression (audit 2026-07-15): log appends salt the key with the node id, so two nodes
    /// appending in the same wall-ms (both stamping the same HLC) write DISTINCT keys and both
    /// survive — the old un-salted `log/{stream}/{hlc}` collided on one key and LWW silently
    /// dropped one append (digest-invisible). Same HLC, two node salts ⇒ two live entries.
    #[test]
    fn regression_same_hlc_cross_node_log_appends_coexist() {
        let kv = KvState::new(0);
        let hlc = 0x0000_0100_0000_0000u64;
        apply_and_notify(&kv, &GossipUpdate { sender: 1,
            key: Arc::from(format!("log/s/{hlc:016x}/10.0.0.1:5001").as_str()),
            value: Bytes::from_static(b"a"), timestamp: hlc, nonce: 1, ttl: 1, is_tombstone: false });
        apply_and_notify(&kv, &GossipUpdate { sender: 2,
            key: Arc::from(format!("log/s/{hlc:016x}/10.0.0.1:5002").as_str()),
            value: Bytes::from_static(b"b"), timestamp: hlc, nonce: 2, ttl: 1, is_tombstone: false });
        let live = kv.store.pin().iter()
            .filter(|(k, v)| k.starts_with("log/s/") && v.data.is_some()).count();
        assert_eq!(live, 2, "both same-HLC cross-node appends must survive (no key collision)");
    }

    // `concurrent_quorum_trackers_coexist_and_remove_only_self` moved to the upper
    // crate (`agent::kv_quorum` tests) with the quorum overlay — it exercises
    // `install_tracker`/`remove_tracker`, which live there (ROADMAP §v2.0 M1 Stage 3b).

    /// Concurrent-stress coverage for `apply_and_notify` beyond the single
    /// tombstone/insert pair (M2 Run-18 improvement target #2): 8 threads of
    /// random insert/tombstone churn with colliding timestamps over a shared
    /// keyspace spanning plain, `grp/`, `cap/{node}/{ns}/{name}`, and
    /// `cap/{node}/locality/self` keys. Afterwards every secondary structure
    /// — prefix index, `cap_ns_index`, `peer_localities` — must agree with
    /// the store in BOTH directions for every key.
    #[test]
    fn secondary_structures_consistent_under_concurrent_churn() {
        let kv = KvState::new(0);

        let plain: Vec<Arc<str>> =
            (0..40).map(|i| Arc::from(format!("stress/k{i}").as_str())).collect();
        let grp: Vec<Arc<str>> =
            (0..20).map(|i| Arc::from(format!("grp/g{i}/m").as_str())).collect();
        // All cap keys share one cap_ns identity bucket ("cap/ns/skill") so
        // bucket insert/remove contend on the same inner map.
        let cap: Vec<Arc<str>> = (0..20)
            .map(|i| Arc::from(format!("cap/127.0.0.1:{}/ns/skill", 9000 + i).as_str()))
            .collect();
        let loc: Vec<Arc<str>> = (0..8)
            .map(|i| Arc::from(format!("cap/127.0.0.1:{}/locality/self", 9500 + i).as_str()))
            .collect();
        let keys: Vec<Arc<str>> =
            plain.iter().chain(&grp).chain(&cap).chain(&loc).cloned().collect();
        let loc_payload = LocalityPath::new(["eu", "az1"]).encode();

        let threads = 8;
        let ops_per_thread = 30_000u64;
        let nonce_base = AtomicU64::new(1);
        std::thread::scope(|s| {
            for _ in 0..threads {
                s.spawn(|| {
                    let mut rng = fastrand::Rng::new();
                    for _ in 0..ops_per_thread {
                        let key = &keys[rng.usize(..keys.len())];
                        let is_tombstone = rng.u8(..10) < 4;
                        // Small timestamp range so concurrent writers collide
                        // on ties and on either side of each other constantly.
                        let ts = rng.u64(1..64);
                        let value = if is_tombstone {
                            Bytes::new()
                        } else if key.ends_with("/locality/self") {
                            loc_payload.clone()
                        } else {
                            Bytes::from(format!("v{ts}"))
                        };
                        apply_and_notify(&kv, &GossipUpdate {
                            sender: 1,
                            key: Arc::clone(key),
                            value,
                            timestamp: ts,
                            nonce: nonce_base.fetch_add(1, Ordering::Relaxed),
                            ttl: 1,
                            is_tombstone,
                        });
                    }
                });
            }
        });

        let store_guard = kv.store.pin();
        let idx_guard = kv.prefix_index.pin();
        let ns_guard = kv.cap_ns_index.pin();
        let loc_guard = kv.peer_localities.pin();
        for key in &keys {
            let live = store_guard.get(key.as_ref()).is_some_and(|e| e.data.is_some());
            let seg = key.split('/').next().unwrap();
            let in_prefix = idx_guard
                .get(seg)
                .is_some_and(|b| b.pin().contains_key(key.as_ref()));
            assert_eq!(
                in_prefix, live,
                "prefix index diverged from store for {key} (live={live})"
            );
            if let Some(identity) = cap_ns_index_key(key) {
                let in_ns = ns_guard
                    .get(identity.as_ref())
                    .is_some_and(|b| b.pin().contains_key(key.as_ref()));
                assert_eq!(
                    in_ns, live,
                    "cap_ns_index diverged from store for {key} (live={live})"
                );
            }
            if let Some(node_id_str) = key
                .strip_prefix("cap/")
                .and_then(|r| r.strip_suffix("/locality/self"))
            {
                let node_id: NodeId = node_id_str.parse().unwrap();
                assert_eq!(
                    loc_guard.contains_key(&node_id), live,
                    "peer_localities diverged from store for {key} (live={live})"
                );
            }
        }
    }
}

#[cfg(test)]
mod prop_tests {
    use super::*;
    use crate::framing::GossipUpdate;
    use bytes::Bytes;
    use proptest::prelude::*;

    /// Build an update with a unique nonce derived from the timestamp so repeated
    /// application of the same logical event is idempotent in the seen-set.
    fn update(ts: u64, is_tombstone: bool) -> GossipUpdate {
        GossipUpdate {
            sender: 0,
            key: Arc::from("k"),
            value: if is_tombstone { Bytes::new() } else { Bytes::from_static(b"v") },
            timestamp: ts,
            nonce: ts,
            ttl: 1,
            is_tombstone,
        }
    }

    proptest! {
        /// Convergence: applying the same set of updates in any order produces identical state.
        /// Restricted to distinct timestamps because same-timestamp data (non-tombstone) writes
        /// are not commutative — the first one applied wins, by design.
        #[test]
        fn lww_convergence_any_order(
            mut pairs in prop::collection::vec((1u64..=10_000u64, any::<bool>()), 1..=10usize)
        ) {
            // Enforce distinct timestamps to keep the property commutative.
            pairs.dedup_by_key(|(ts, _)| *ts);
            let store_a: papaya::HashMap<Arc<str>, StoreEntry> = papaya::HashMap::new();
            let store_b: papaya::HashMap<Arc<str>, StoreEntry> = papaya::HashMap::new();
            for (ts, is_tomb) in &pairs {
                apply_to_store(&store_a, &update(*ts, *is_tomb));
            }
            for (ts, is_tomb) in pairs.iter().rev() {
                apply_to_store(&store_b, &update(*ts, *is_tomb));
            }
            let a = store_a.pin().get("k").map(|e| (e.timestamp, e.data.is_none()));
            let b = store_b.pin().get("k").map(|e| (e.timestamp, e.data.is_none()));
            prop_assert_eq!(a, b, "LWW must converge regardless of application order");
        }

        /// The winning entry is always the one with the highest timestamp.
        /// On a tie the tombstone wins regardless of application order.
        #[test]
        fn lww_winner_is_max_timestamp(
            ts_a: u64, is_tomb_a: bool, ts_b: u64, is_tomb_b: bool
        ) {
            let store: papaya::HashMap<Arc<str>, StoreEntry> = papaya::HashMap::new();
            apply_to_store(&store, &update(ts_a, is_tomb_a));
            apply_to_store(&store, &update(ts_b, is_tomb_b));
            let entry = store.pin().get("k").cloned().unwrap();
            if ts_a > ts_b {
                prop_assert_eq!(entry.timestamp, ts_a);
                prop_assert_eq!(entry.data.is_none(), is_tomb_a);
            } else if ts_b > ts_a {
                prop_assert_eq!(entry.timestamp, ts_b);
                prop_assert_eq!(entry.data.is_none(), is_tomb_b);
            } else {
                // Equal timestamps: tombstone beats data.
                prop_assert_eq!(entry.timestamp, ts_a);
                if is_tomb_a || is_tomb_b {
                    prop_assert!(entry.data.is_none(), "tombstone must win equal-timestamp tie");
                }
            }
        }

        /// Comprehensive input-fuzz gate (audit 2026-07-15, pass-4 sweep): the decode→PROCESS surface
        /// the decode-only cargo-fuzz targets miss. An arbitrary decoded gossip frame (peer-controlled
        /// key/value/timestamp/ttl/tombstone) driven through `hlc.observe` → `apply_and_notify` →
        /// `hlc.tick` must never panic. `max_drift_ms = 0` exercises the HLC observe→tick wrap path
        /// (a u64::MAX timestamp with the drift bound disabled), and `apply_and_notify` covers the
        /// LWW/index/hash/live-count arithmetic. Runs under overflow-checks, so any unguarded op fails.
        #[test]
        fn fuzz_apply_observe_tick_never_panics(
            key   in "[a-z0-9/]{0,40}",
            value in proptest::collection::vec(any::<u8>(), 0..64),
            ts    in any::<u64>(),
            tomb  in any::<bool>(),
            ttl   in any::<u8>(),
            nonce in any::<u64>(),
        ) {
            let kv  = KvState::new(0);
            let hlc = crate::hlc::Hlc::with_max_drift(0);
            let upd = GossipUpdate {
                sender: 0, key: Arc::from(key.as_str()), value: Bytes::from(value),
                timestamp: ts, nonce, ttl, is_tombstone: tomb,
            };
            hlc.observe(upd.timestamp); // HLC poison path (u64::MAX ts, drift disabled)
            apply_and_notify(&kv, &upd); // apply / LWW / secondary-index / hash / live-count
            let _ = hlc.tick();          // pack/carry wrap path after a poisoned observe
        }
    }

    /// **Run 62 probe (P1).** Order-independence claimed for the LWW tie-break, tested here over
    /// *every* permutation of four updates that mix an equal-timestamp data tie, a tombstone at the
    /// same timestamp, and an older write — not the two-order case the sibling test covers. The
    /// tombstone must win the tie in all 24 orders, and the older write must never resurrect.
    #[test]
    fn lww_converges_under_every_apply_order_with_a_tombstone_in_the_tie() {
        let updates = [
            GossipUpdate { sender: 1, key: "k".into(), value: Bytes::from_static(b"a"),
                           timestamp: 100, nonce: 1, ttl: 1, is_tombstone: false },
            GossipUpdate { sender: 2, key: "k".into(), value: Bytes::from_static(b"b"),
                           timestamp: 100, nonce: 2, ttl: 1, is_tombstone: false },
            GossipUpdate { sender: 3, key: "k".into(), value: Bytes::new(),
                           timestamp: 100, nonce: 3, ttl: 1, is_tombstone: true },
            GossipUpdate { sender: 4, key: "k".into(), value: Bytes::from_static(b"zzz"),
                           timestamp: 99, nonce: 4, ttl: 1, is_tombstone: false },
        ];
        fn permutations(n: usize) -> Vec<Vec<usize>> {
            if n == 1 { return vec![vec![0]]; }
            let mut out = Vec::new();
            for p in permutations(n - 1) {
                for i in 0..=p.len() {
                    let mut q = p.clone(); q.insert(i, n - 1); out.push(q);
                }
            }
            out
        }
        let mut hashes = std::collections::BTreeSet::new();
        for order in permutations(4) {
            let store: papaya::HashMap<Arc<str>, StoreEntry> = papaya::HashMap::new();
            for i in order { apply_to_store(&store, &updates[i]); }
            let e = store.pin().get("k").cloned().expect("the key exists in every order");
            assert_eq!(e.data, None, "the tombstone wins the equal-timestamp tie in every order");
            assert_eq!(e.timestamp, 100, "the older write never resurrects");
            hashes.insert(store_hash(&store));
        }
        assert_eq!(hashes.len(), 1, "24 apply orders, one store hash");
    }
}
