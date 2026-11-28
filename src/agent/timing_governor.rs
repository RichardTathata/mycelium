//! Cluster-wide live timing reconfiguration (WS-C / M10.2) — **intent-governed, fence-free**.
//!
//! M10.1 made the timing params (`health_check_interval_secs`, `reconnect_backoff_secs`)
//! hot-reloadable (the loops re-read [`HotConfig`] each cycle). This module distributes a change
//! *cluster-wide* the Mycelium way — **management = intent + local reconcile** (the same transport
//! the elastic governor uses, [`super::intent`]) — and **deliberately without a consensus fence**.
//!
//! ## Why no fence (the load-bearing decision)
//!
//! The ROADMAP's original M10 proposed a consensus fence (agree a config version, drain, restart,
//! confirm cluster-wide-atomic-or-rollback). Examined against the shipped substrate, the fence is
//! unnecessary — and importing it would violate Core Principle 1 (no coordinator):
//!
//! 1. **Within a node, apply atomically.** A [`TimingIntent`] carries the whole timing set and is
//!    applied in one reconcile pass, so no loop ever observes a half-applied config — closing the
//!    only *correctness* hazard the ROADMAP names.
//! 2. **Across nodes, transient variation is benign.** Mycelium is eventually-consistent and
//!    self-healing by design. A window where some nodes run the old `health_check_interval` and some
//!    the new is a *transient suboptimality* (slightly different detection latency), **not** a safety
//!    violation — no split-brain, no data loss; the cluster converges as each node reconciles. Paying
//!    for a coordinator to prevent a state the substrate already tolerates and heals is the
//!    coordinator trap.
//!
//! So the *end* (live cluster-wide timing reconfiguration) is delivered; the consensus *means* is
//! consciously declined. Newest-wins, **local-wins** (a node-local `set_*` pins the node — it is
//! sovereign over its own config), **evaporating** (TTL → self-heal to the static baseline). Human
//! and agent publishers are substrate-identical — intent, never command.

use serde::{Deserialize, Serialize};
use std::sync::Arc;
use std::sync::atomic::Ordering;

use crate::agent::TaskCtx;
use crate::node_id::NodeId;
use mycelium_core::kv_handle::KvHandle;

/// KV key carrying the fleet timing intent (evaporating soft-state).
pub const TIMING_INTENT_KEY: &str = "sys/govern/timing";
const TIMING_PREFIX: &str = "sys/govern/timing";
/// Intent freshness window. Beyond this a `TimingIntent` evaporates and non-pinned nodes self-heal
/// to their static baseline.
pub const TIMING_INTENT_TTL_MS: u64 = 30_000;

/// A cluster-wide timing intent. `0` for a field means "do not govern this field" (leave the node's
/// own value). `target = None` ⇒ whole fleet; `Some(node)` ⇒ only that node applies it. An intent
/// **replaces** the previous one (ER31): a field it leaves at `0` — or sets outside the bound —
/// returns to the node's own value, rather than keeping what an earlier intent set.
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
pub struct TimingIntent {
    pub health_check_interval_secs: u64,
    pub reconnect_backoff_secs: u64,
    #[serde(default)]
    pub target: Option<NodeId>,
    #[serde(default)]
    pub written_at_ms: u64,
}

impl TimingIntent {
    /// Would a node apply this? `0` leaves a field as it is; otherwise the value must be inside
    /// `validate()`'s bound — `apply` ignores anything else, so publishing it would govern nothing
    /// while reporting success (R9's third door, verification policy 2026-10-06).
    pub fn check(&self) -> Result<(), crate::GossipError> {
        for (field, v, max) in [
            ("health_check_interval_secs", self.health_check_interval_secs, 3600u64),
            ("reconnect_backoff_secs", self.reconnect_backoff_secs, 300u64),
        ] {
            if v > max {
                return Err(crate::GossipError::InvalidField {
                    field,
                    reason: format!("{v} is above {max}, the bound validate() applies and every node's reconciler enforces; 0 leaves the field as it is"),
                });
            }
        }
        // An intent that governs neither setting is newest-wins at the key, so it would *replace* the
        // previous intent while changing nothing — the review of #544. Release governance by not
        // publishing: an intent lapses with its lease.
        if self.health_check_interval_secs == 0 && self.reconnect_backoff_secs == 0 {
            return Err(crate::GossipError::InvalidField {
                field: "health_check_interval_secs",
                reason: "the intent governs neither setting; to release governance, stop publishing (an intent lapses with its lease)".into(),
            });
        }
        Ok(())
    }
}

impl super::intent::FleetIntent for TimingIntent {
    fn written_at_ms(&self) -> u64 { self.written_at_ms }
    fn stamp(&mut self, now_ms: u64) { self.written_at_ms = now_ms; }
    fn target(&self) -> Option<&NodeId> { self.target.as_ref() }
}

/// Apply a fresh fleet intent to this node — **unless** timing is locally pinned (local-wins). Only
/// non-zero, in-bound fields are governed; every other unpinned field returns to the static baseline
/// (`0` = use config), so the intent replaces the previous one (ER31, R9-03).
fn apply(ctx: &Arc<TaskCtx>, intent: &TimingIntent) {
    // Per-param local-wins (pass 5): a node that pinned only one param still accepts fleet governance
    // of the other. Bound live intent values to the same ranges `config::validate()` enforces — the
    // live TimingIntent path SKIPS validate(), so a hostile `{health: u64::MAX}` otherwise stalls the
    // health/eviction/fan-out loop fleet-wide until the intent evaporates (audit 2026-07-15 pass 5).
    // (`validate()`: health ∈ [1,3600], reconnect ∈ [1,300].)
    let governed = |v: u64, max: u64| if (1..=max).contains(&v) { v } else { 0 };
    if !ctx.hot.health_locally_pinned.load(Ordering::Relaxed) {
        ctx.hot.health_check_interval_secs.store(governed(intent.health_check_interval_secs, 3600), Ordering::Relaxed);
    }
    if !ctx.hot.reconnect_locally_pinned.load(Ordering::Relaxed) {
        ctx.hot.reconnect_backoff_secs.store(governed(intent.reconnect_backoff_secs, 300), Ordering::Relaxed);
    }
}

/// Revert fleet-applied timing to the static baseline (`0` = use config) — unless locally pinned.
/// Called when the intent evaporates / is not for this node, so timing self-heals if governance dies.
fn revert(ctx: &Arc<TaskCtx>) {
    // Per-param: revert only the params this node has NOT locally pinned (pass 5).
    if !ctx.hot.health_locally_pinned.load(Ordering::Relaxed) {
        ctx.hot.health_check_interval_secs.store(0, Ordering::Relaxed);
    }
    if !ctx.hot.reconnect_locally_pinned.load(Ordering::Relaxed) {
        ctx.hot.reconnect_backoff_secs.store(0, Ordering::Relaxed);
    }
}

/// Spawn the timing-intent reconcile loop (reconcile on change + on a TTL/2 tick). Started at
/// `agent.start()` regardless of config — it is inert until a `TimingIntent` is published, and an
/// evaporated intent self-heals via `revert`.
pub fn spawn_timing_reconciler(ctx: &Arc<TaskCtx>) {
    let apply_ctx = Arc::clone(ctx);
    let revert_ctx = Arc::clone(ctx);
    super::intent::spawn_intent_reconciler::<TimingIntent, _, _>(
        ctx,
        TIMING_PREFIX,
        TIMING_INTENT_KEY,
        TIMING_INTENT_TTL_MS,
        move |i| apply(&apply_ctx, i),
        move || revert(&revert_ctx),
    );
}

/// Publish a `TimingIntent` to the fleet (or one `target` node). Intent, not command — any node may
/// publish; every node reconciles. Returns whether the write was queued.
///
/// # Errors
/// An intent no node would apply ([`TimingIntent::check`]) is refused and nothing is published.
pub fn publish_timing_intent(ctx: &Arc<TaskCtx>, intent: TimingIntent) -> Result<bool, crate::GossipError> {
    intent.check()?;
    let kv = KvHandle::from_core(Arc::clone(&ctx.core));
    Ok(super::intent::publish_intent(&kv, TIMING_INTENT_KEY, intent))
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::agent::intent::FleetIntent;

    /// R9-03's sibling: the timing governor replaces too — a later intent that governs only the health interval
    /// returns the reconnect backoff to the node's own (`0`, use config), and a value outside the bound governs
    /// nothing rather than keeping the previous intent's. Seen failing first: the backoff stayed at 9.
    #[tokio::test]
    async fn a_narrower_timing_intent_returns_the_unnamed_field_to_the_baseline() {
        let port = crate::test_util::alloc_port();
        let mut cfg = crate::GossipConfig::default();
        cfg.bind_port = port;
        let agent = crate::GossipAgent::new(NodeId::new("127.0.0.1", port).unwrap(), cfg);
        let ctx = &agent.task_ctx;
        let intent = |h, r| TimingIntent { health_check_interval_secs: h, reconnect_backoff_secs: r, target: None, written_at_ms: 0 };
        apply(ctx, &intent(7, 9));
        assert_eq!(ctx.hot.health_check_interval_secs.load(Ordering::Relaxed), 7);
        assert_eq!(ctx.hot.reconnect_backoff_secs.load(Ordering::Relaxed), 9);
        apply(ctx, &intent(5, 0));
        assert_eq!(ctx.hot.health_check_interval_secs.load(Ordering::Relaxed), 5);
        assert_eq!(ctx.hot.reconnect_backoff_secs.load(Ordering::Relaxed), 0, "the unnamed field is the node's own again");
        apply(ctx, &intent(99_999, 4));
        assert_eq!(ctx.hot.health_check_interval_secs.load(Ordering::Relaxed), 0, "an out-of-bound value governs nothing");
        assert_eq!(ctx.hot.reconnect_backoff_secs.load(Ordering::Relaxed), 4);
        // A pinned field is the node's: untouched by either.
        ctx.hot.reconnect_locally_pinned.store(true, Ordering::Relaxed);
        apply(ctx, &intent(5, 0));
        assert_eq!(ctx.hot.reconnect_backoff_secs.load(Ordering::Relaxed), 4);
    }

    #[test]
    fn timing_intent_round_trips_and_stamps() {
        let mut i = TimingIntent {
            health_check_interval_secs: 3,
            reconnect_backoff_secs: 7,
            target: None,
            written_at_ms: 0,
        };
        i.stamp(123);
        assert_eq!(i.written_at_ms(), 123);
        assert!(i.target().is_none());
        let bytes = mycelium_core::serde_fixint::to_vec(&i).unwrap();
        let back: TimingIntent = mycelium_core::serde_fixint::from_slice(&bytes).unwrap();
        assert_eq!(back, i);
    }
}
