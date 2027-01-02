//! Consensus operations — [`ConsensusHandle`].
//!
//! Wraps the agreement primitives (Layer III — prepare, propose, commit):
//! group proposals, cluster-wide proposals, cross-group proposals,
//! distributed locks, leader election, trust-slice declarations,
//! and the consistent KV overlay.
//!
//! Obtain a handle via [`GossipAgent::consensus`](crate::GossipAgent::consensus).

use crate::consensus::{
    consensus_kind, consensus_ns, outcome, ConsensusConfig, ConsensusListenerHandle,
    ConsensusResult, OpaqueRecompute, Proposed,
};
use crate::node_id::NodeId;
use crate::signal::SignalScope;
use ahash::AHashSet;
use bytes::Bytes;
use std::{
    sync::Arc,
    time::{Duration, SystemTime, UNIX_EPOCH},
};
use tracing::warn;

use super::TaskCtx;
use super::helpers::{
    cached_group_members_ctx, compute_quorum_size,
    kv_get, kv_scan_prefix, kv_set, make_consensus_engine_ctx,
    suggest_leader_ctx, declared_electorate_min, resolve_electorate, Electorate};
use super::opacity::{
    count_opaque_members_ctx, count_opaque_system_ctx, effective_opacity_ctx,
    peer_load_ctx, count_opaque_members_in_kv, count_opaque_all_in_kv,
};

// Re-export public types used by callers.
pub use super::overlay_consistent::{ConsistencyError, LockGuard};

/// Domain handle for consensus operations. Obtained via [`GossipAgent::consensus()`](crate::GossipAgent::consensus).
///
/// Provides group proposals, cluster-wide proposals, cross-group proposals,
/// distributed locks, leader election, trust-slice declarations,
/// and the consistent KV overlay.
///
/// The handle is `Clone + Send + Sync` and can be stored, moved across tasks,
/// or captured in closures.
#[derive(Clone)]
pub struct ConsensusHandle {
    pub(crate) ctx: Arc<TaskCtx>,
}

/// A proposal's outcome in the receipt vocabulary (item 1 PR 2): the commit's receipt as the engine built it, or the
/// refusal by its name in [`CommitError`](crate::CommitError).
pub(crate) fn receipt_from(proposed: crate::consensus::Proposed) -> Result<crate::CommitReceipt, crate::CommitError> {
    use crate::CommitError;
    let refused = match proposed {
        Ok(receipt) => return Ok(receipt),
        Err(refused) => refused,
    };
    match refused {
        // Not reachable (`Proposed`): a commit is a receipt. Were one to arrive here it carries no durability, so it is
        // not turned into a receipt that would have to invent one.
        ConsensusResult::Committed { slot, .. } => Err(CommitError::DeliveryUnknown { slot, ballots_tried: 0 }),
        ConsensusResult::Timeout { slot, ballots_tried, .. } => {
            Err(CommitError::DeliveryUnknown { slot, ballots_tried })
        }
        // No electorate, so nothing was proposed and nothing can be in flight. This is a *refusal*,
        // not a `DeliveryUnknown`: the distinction is the contract's own (`contracts-receipts.md`
        // §1) — a timeout may still commit later, a refusal never will.
        ConsensusResult::ElectorateUnavailable { slot, observed_members, declared_min, .. } =>
            Err(CommitError::ElectorateUnavailable { slot, observed_members, declared_min }),
        ConsensusResult::NotAMember { slot, group } => Err(CommitError::NotAMember { slot, group }),
        ConsensusResult::ElectorateNotGoverned { slot, group } => Err(CommitError::ElectorateNotGoverned { slot, group }),
        ConsensusResult::ElectorateStale { slot, group, epoch, seen_epoch } => Err(CommitError::ElectorateStale { slot, group, epoch, seen_epoch }),
        ConsensusResult::ElectorateMismatch { slot, group, detail } => Err(CommitError::ElectorateMismatch { slot, group, detail }),
        ConsensusResult::ClockApart { slot, detail } => Err(CommitError::ClockApart { slot, detail }),
        // ER29: a slot already decided for this value is, to the receipt path, a slot this call did not win.
        ConsensusResult::Superseded { slot, ballot } | ConsensusResult::AlreadyDecided { slot, ballot } =>
            Err(CommitError::Superseded { slot, ballot }),
        ConsensusResult::TopologyUnsatisfied { slot, distinct_domains, domains_required, .. } => {
            Err(CommitError::TopologyUnsatisfied {
                slot,
                distinct: distinct_domains,
                required: domains_required,
            })
        }
    }
}

/// Why [`ConsensusHandle::acquire`] issued no guard.
pub(crate) struct NotAcquired {
    pub(crate) error:     ConsistencyError,
    /// A `Timeout` that ran out of ballots to other proposers, so another try may win; never one that nobody answered.
    pub(crate) contended: bool,
}

/// A node that is not free lets others go ahead: a proposal of its own waits up to twice this, by how full it is. So does one that is not the suggested leader, once this.
const SELF_DEFER_MS: u64 = 50;

impl ConsensusHandle {
    // ── Signal window helper ─────────────────────────────────────────────────

    fn signal_window(&self) -> Duration {
        Duration::from_secs(self.ctx.config.signal_window_secs)
    }

    // ── Consensus ops ────────────────────────────────────────────────────────

    /// Watches a consensus slot: the receiver holds what [`consensus_get`](Self::consensus_get) reads, from now on.
    ///
    /// It fires when a decision's record reaches this node (a renewal's too), when a large value arrives after its record, and
    /// when the decision is released. **It does not fire when a lease runs out**: that is no write, so a reader that waits for
    /// a leader to be gone reads `consensus_get` at the lease's end. It is a task behind the store, so right after a write of this
    /// node's own, wait for `changed()` or read `consensus_get`. Call it within a tokio runtime; it ends with the node.
    #[must_use]
    pub fn consensus_rx(&self, slot: &str) -> tokio::sync::watch::Receiver<Option<Bytes>> {
        // The slot's records, not `consensus/committed/{slot}`: that key can come before the record, and then nothing told the
        // reader of the record itself.
        let mut records = mycelium_core::ops::kv_subscribe_prefix(&self.ctx, crate::consensus_life::slot_prefix(slot));
        let (ctx, slot) = (Arc::clone(&self.ctx), slot.to_string());
        let read = move || crate::consensus::live_decision(&ctx.kv_state, &slot).map(|d| (d.token, d.value));
        let mut last = read();
        let (tx, rx) = tokio::sync::watch::channel(last.as_ref().map(|(_, v)| v.clone()));
        let mut shutdown = self.ctx.shutdown_tx.subscribe();
        self.ctx.spawn_task(async move {
            loop {
                tokio::select! {
                    biased;
                    _ = shutdown.wait_for(|v| *v) => return,
                    _ = tx.closed() => return,
                    changed = records.changed() => if changed.is_err() { return },
                }
                let now = read();
                if now != last {
                    tx.send_replace(now.as_ref().map(|(_, v)| v.clone()));
                    last = now;
                }
            }
        });
        rx
    }

    /// Returns the **live** committed value for a consensus slot, or `None`.
    ///
    /// Lease-aware: when the slot was committed with
    /// [`ConsensusConfig::committed_lease_secs`] set, a value whose lease
    /// window has elapsed reads as `None` — the slot has reopened for
    /// re-proposal. Permanent commitments (the default) never expire.
    pub fn consensus_get(&self, slot: &str) -> Option<Bytes> {
        crate::consensus::live_committed_value(&self.ctx.kv_state, slot)
    }

    /// Declares this node's quorum trust slice for `group` (SCP §3.1).
    ///
    /// Stored at `consensus/trust/{group}/{node_id}` and gossip-synced to all peers.
    ///
    /// With `ConsensusConfig::use_trust_slices` set, a proposer on this node counts **only**
    /// votes from the declared peers — the ballot loop in `consensus.rs` filters the tally on
    /// this set — which makes it a fixed *eligible* voter set. The quorum **size** is unchanged:
    /// simple majority over the observed roster, or `quorum_size`. Without the flag the
    /// declaration is stored and never consulted. Slice-based quorum *intersection* (SCP §3.1
    /// proper) is not implemented. (This comment used to say the protocol ignored slices
    /// entirely; the tally filter has existed alongside it — doc drift found 2026-09-26.)
    pub fn declare_trust(&self, group: &str, trusted_peers: &[NodeId]) {
        let key = format!("{}{}/{}", consensus_ns::TRUST, group, self.ctx.node_id);
        if let Ok(encoded) = mycelium_core::serde_fixint::to_vec(trusted_peers) {
            let _ = kv_set(&self.ctx, Arc::from(key.as_str()), Bytes::from(encoded));
        }
        let member_prefix = crate::signal::grp_prefix(group);
        let members: AHashSet<String> = kv_scan_prefix(&self.ctx, &member_prefix)
            .into_iter()
            .filter_map(|(k, _)| k.strip_prefix(&member_prefix).map(str::to_string))
            .collect();
        for peer in trusted_peers {
            if !members.contains(&peer.to_string()) {
                warn!(
                    group, peer = %peer,
                    "declare_trust: peer is not a current group member; \
                     use_trust_slices=true will time out waiting for their vote"
                );
            }
        }
    }

    /// Returns all declared trust slices for `group`, keyed by declaring node.
    pub fn group_trust(&self, group: &str) -> Vec<(NodeId, Vec<NodeId>)> {
        let prefix = format!("{}{}/", consensus_ns::TRUST, group);
        kv_scan_prefix(&self.ctx, &prefix)
            .into_iter()
            .filter_map(|(key, bytes)| {
                let node_str = key.strip_prefix(&prefix)?;
                let node_id: NodeId = node_str.parse().ok()?;
                let peers = mycelium_core::serde_fixint::from_slice::<Vec<NodeId>>(&bytes).ok()?;
                Some((node_id, peers))
            })
            .collect()
    }

    /// Returns the group member with the lowest observed load for `kind`.
    ///
    /// Iterates `grp/{group}/` for member NodeIds, then reads `load/{member}/{kind}`
    /// from Layer I for each. Members with no load entry are ranked lowest
    /// (transparent). Returns the lowest-load member, or `self.node_id` when the
    /// group is empty or no members have load data within `max_age`.
    ///
    /// `max_age` is used for pheromone evaporation — entries older than this are
    /// treated as transparent. Ties are broken deterministically by `id_hash()`.
    pub fn suggest_leader(&self, group: &str, kind: &str, max_age: Duration) -> NodeId {
        suggest_leader_ctx(&self.ctx, group, kind, max_age)
    }

    /// Proposes `value` for a named `slot` within a group.
    ///
    /// Blocks until quorum commits, another node commits first, or all ballot
    /// attempts are exhausted.
    ///
    /// Quorum defaults to `floor(N/2)+1` where N is the current group member
    /// count. Set `config.quorum_size > 0` to override.
    ///
    /// [`group_propose_receipt`](Self::group_propose_receipt) is the same proposal, answering with what the commit
    /// established on this node's disk too.
    pub async fn group_propose(
        &self,
        group:  &str,
        slot:   &str,
        value:  Bytes,
        config: ConsensusConfig,
    ) -> ConsensusResult {
        outcome(self.propose_to_group(group, slot, value, config).await)
    }

    /// The proposal behind [`group_propose`](Self::group_propose) and its receipt form.
    #[tracing::instrument(level = "debug", name = "group_propose", skip(self, value), fields(node = %self.ctx.node_id))]
    async fn propose_to_group(
        &self,
        group:  &str,
        slot:   &str,
        value:  Bytes,
        config: ConsensusConfig,
    ) -> Proposed {
        let local_opacity = effective_opacity_ctx(&self.ctx, consensus_kind::PROPOSE);
        if local_opacity > 0.0 && config.ballot_retry_jitter_ms > 0 {
            let defer_ms = (local_opacity * config.ballot_retry_jitter_ms.min(SELF_DEFER_MS) as f32 * 2.0) as u64;
            mycelium_core::sim_seam::sleep_ms("consensus/defer", defer_ms).await;
        }
        if config.use_suggest_leader && config.ballot_retry_jitter_ms > 0 {
            let suggested = suggest_leader_ctx(&self.ctx, group, consensus_kind::PROPOSE, self.signal_window());
            if suggested != self.ctx.node_id {
                mycelium_core::sim_seam::sleep_ms("consensus/suggest-defer", config.ballot_retry_jitter_ms.min(SELF_DEFER_MS)).await;
            }
        }
        let roster_ttl = Duration::from_secs(self.ctx.config.health_check_interval_secs);
        let cached = cached_group_members_ctx(&self.ctx, group, roster_ttl);
        let member_ids: AHashSet<String> = cached.members
            .iter()
            .map(NodeId::to_string)
            .collect();
        let freshness = Duration::from_millis(super::opacity::opaque_freshness_ms(&self.ctx.config));
        // The electorate must be **established**, not inferred from absence. An empty roster used
        // to be counted as one member with a quorum of one, which this proposer's own self-vote
        // satisfied — so every node committed its own candidate unopposed. See
        // `helpers::resolve_electorate` and `ConsensusResult::ElectorateUnavailable`.
        let declared_min = declared_electorate_min(&self.ctx, group);
        let raw_members = match resolve_electorate(member_ids.len(), declared_min) {
            Electorate::Established(n) => n,
            Electorate::Unavailable { observed, declared_min } =>
                return Err(ConsensusResult::ElectorateUnavailable {
                    slot:  Arc::from(slot),
                    group: Arc::from(group),
                    observed_members: observed,
                    declared_min,
                }),
        };
        let active_members = if config.count_opaque_as_absent {
            let opaque_count = count_opaque_members_ctx(&self.ctx, &member_ids, freshness);
            raw_members.saturating_sub(opaque_count).max(1)
        } else {
            raw_members
        };
        let quorum = compute_quorum_size(config.quorum_size, active_members);
        let opaque_recompute = if config.count_opaque_as_absent {
            let kv_cb  = Arc::clone(&self.ctx.kv_state);
            let ids_cb = member_ids.clone();
            let freshness_ms = freshness.as_millis() as u64;
            let count_opaque: Arc<dyn Fn() -> usize + Send + Sync> = Arc::new(move || {
                let now_ms = SystemTime::now()
                    .duration_since(UNIX_EPOCH)
                    .unwrap_or_default()
                    .as_millis() as u64;
                count_opaque_members_in_kv(&kv_cb, &ids_cb, freshness_ms, now_ms)
            });
            Some(OpaqueRecompute { total_members: raw_members, config_quorum: config.quorum_size, count_opaque })
        } else {
            None
        };
        let topology_policy = self.ctx.config.topology_policies.get(group).cloned();
        make_consensus_engine_ctx(
            &self.ctx,
            config.abstain_when_opaque, config.use_trust_slices, config.max_abstain_ballots,
            topology_policy,
        )
            .propose_receipt(SignalScope::Group(Arc::from(group)), Arc::from(slot), value, quorum, config, opaque_recompute)
            .await
    }

    /// [`cluster_propose`](Self::cluster_propose), answering with a **receipt** instead of a
    /// four-variant result (contracts axis item 1 PR 2; `docs/design/contracts-receipts.md`).
    ///
    /// The difference that matters is `Timeout`: it becomes
    /// [`CommitError::DeliveryUnknown`](crate::CommitError::DeliveryUnknown), which says what is
    /// true — the value may or may not have committed elsewhere — rather than inviting the reading
    /// that nothing happened. On success the receipt carries the **local-sync** rung explicitly, so
    /// "the cluster agreed" and "this node has it on disk" are two separate statements instead of
    /// one collapsed `bool`.
    ///
    /// [`LocalDurability`](crate::LocalDurability) keeps three answers apart: `OnDisk`, `NotConfigured` (no
    /// `[persistence]`, so nothing was promised) and `Failed` (a node that should have written it did not establish
    /// that it had). [`ConsensusResult`] carries none of them.
    pub async fn cluster_propose_receipt(
        &self,
        slot:   &str,
        value:  Bytes,
        config: ConsensusConfig,
    ) -> Result<crate::CommitReceipt, crate::CommitError> {
        receipt_from(self.propose_to_cluster(slot, value, config).await)
    }

    /// [`group_propose`](Self::group_propose), answering with a receipt. See
    /// [`cluster_propose_receipt`](Self::cluster_propose_receipt).
    pub async fn group_propose_receipt(
        &self,
        group:  &str,
        slot:   &str,
        value:  Bytes,
        config: ConsensusConfig,
    ) -> Result<crate::CommitReceipt, crate::CommitError> {
        receipt_from(self.propose_to_group(group, slot, value, config).await)
    }

    /// Proposes `value` for **cluster-wide** consensus (all known peers vote) — the consensus
    /// mirror of [`SignalScope::Cluster`](crate::SignalScope::Cluster). For a subset, use
    /// [`group_propose`](Self::group_propose).
    ///
    /// Quorum defaults to `floor(N/2)+1` where N is `peers + 1` (including self).
    /// Set `config.quorum_size > 0` to override.
    ///
    /// [`cluster_propose_receipt`](Self::cluster_propose_receipt) is the same proposal, answering with what the commit
    /// established on this node's disk too.
    pub async fn cluster_propose(
        &self,
        slot:   &str,
        value:  Bytes,
        config: ConsensusConfig,
    ) -> ConsensusResult {
        outcome(self.propose_to_cluster(slot, value, config).await)
    }

    /// The proposal behind [`cluster_propose`](Self::cluster_propose) and its receipt form.
    #[tracing::instrument(level = "debug", name = "cluster_propose", skip(self, value), fields(node = %self.ctx.node_id))]
    async fn propose_to_cluster(
        &self,
        slot:   &str,
        value:  Bytes,
        config: ConsensusConfig,
    ) -> Proposed {
        let local_opacity = effective_opacity_ctx(&self.ctx, consensus_kind::PROPOSE);
        if local_opacity > 0.0 && config.ballot_retry_jitter_ms > 0 {
            let defer_ms = (local_opacity * config.ballot_retry_jitter_ms.min(SELF_DEFER_MS) as f32 * 2.0) as u64;
            mycelium_core::sim_seam::sleep_ms("consensus/defer", defer_ms).await;
        }
        if config.use_suggest_leader && config.ballot_retry_jitter_ms > 0 {
            let my_fill = local_opacity;
            let is_lightest = peer_load_ctx(&self.ctx, self.signal_window())
                .iter()
                .filter(|(_, k, _)| k.as_ref() == consensus_kind::PROPOSE)
                .all(|(_, _, s)| s.fill_ratio >= my_fill);
            if !is_lightest {
                mycelium_core::sim_seam::sleep_ms("consensus/suggest-defer", config.ballot_retry_jitter_ms.min(SELF_DEFER_MS)).await;
            }
        }
        let n_nodes = (self.ctx.peers.len() + 1).max(1);
        let freshness_ms = super::opacity::opaque_freshness_ms(&self.ctx.config);
        let active_n = if config.count_opaque_as_absent {
            let opaque_count = count_opaque_system_ctx(
                &self.ctx,
                Duration::from_millis(freshness_ms),
            );
            n_nodes.saturating_sub(opaque_count).max(1)
        } else {
            n_nodes
        };
        let quorum = compute_quorum_size(config.quorum_size, active_n);
        let opaque_recompute = if config.count_opaque_as_absent {
            let kv_cb = Arc::clone(&self.ctx.kv_state);
            let count_opaque: Arc<dyn Fn() -> usize + Send + Sync> = Arc::new(move || {
                let now_ms = SystemTime::now()
                    .duration_since(UNIX_EPOCH)
                    .unwrap_or_default()
                    .as_millis() as u64;
                count_opaque_all_in_kv(&kv_cb, freshness_ms, now_ms)
            });
            Some(OpaqueRecompute { total_members: n_nodes, config_quorum: config.quorum_size, count_opaque })
        } else {
            None
        };
        make_consensus_engine_ctx(
            &self.ctx,
            config.abstain_when_opaque, config.use_trust_slices, config.max_abstain_ballots,
            None,
        )
            .propose_receipt(SignalScope::Cluster, Arc::from(slot), value, quorum, config, opaque_recompute)
            .await
    }

    /// Proposes `value` for `slot` requiring independent quorum from each group in `groups`.
    ///
    /// Commits only when **all** specified groups individually reach their configured quorum
    /// fraction.
    pub async fn cross_group_propose(
        &self,
        slot:   &str,
        value:  Bytes,
        groups: Vec<crate::GroupQuorum>,
        config: ConsensusConfig,
    ) -> ConsensusResult {
        outcome(self.propose_across_groups(slot, value, &groups, config).await)
    }

    /// [`cross_group_propose`](Self::cross_group_propose), answering with a receipt. See
    /// [`cluster_propose_receipt`](Self::cluster_propose_receipt).
    pub async fn cross_group_propose_receipt(
        &self,
        slot:   &str,
        value:  Bytes,
        groups: Vec<crate::GroupQuorum>,
        config: ConsensusConfig,
    ) -> Result<crate::CommitReceipt, crate::CommitError> {
        receipt_from(self.propose_across_groups(slot, value, &groups, config).await)
    }

    async fn propose_across_groups(&self, slot: &str, value: Bytes, groups: &[crate::GroupQuorum], config: ConsensusConfig) -> Proposed {
        make_consensus_engine_ctx(&self.ctx, false, false, 0, None)
            .cross_propose(Arc::from(slot), value, groups, config)
            .await
    }

    /// Starts the consensus voter/listener task.
    ///
    /// Nodes that call this participate as voters in all consensus rounds.
    /// Nodes that do not call this still receive committed values via anti-entropy
    /// KV sync but their votes will not be counted.
    ///
    /// Returns a [`ConsensusListenerHandle`] whose drop stops the task. The task
    /// also exits on agent shutdown.
    pub fn start_consensus_listener(&self, config: ConsensusConfig) -> ConsensusListenerHandle {
        let (cancel_tx, cancel_rx) = tokio::sync::oneshot::channel::<()>();
        let shutdown_rx = self.ctx.shutdown_tx.subscribe();
        let engine = make_consensus_engine_ctx(
            &self.ctx,
            config.abstain_when_opaque,
            config.use_trust_slices,
            config.max_abstain_ballots,
            None,
        );
        // Register the voter's signal handlers *before* spawning so that a
        // PROPOSE or COMMIT arriving before the task's first poll is queued
        // rather than dropped — otherwise this node silently fails to vote on
        // proposals raced against listener startup.
        let rx_propose = self.ctx.signal_handlers.register_with_capacity(
            std::sync::Arc::from(consensus_kind::PROPOSE), 512,
        );
        let rx_commit = self.ctx.signal_handlers.register_with_capacity(
            std::sync::Arc::from(consensus_kind::COMMIT), 256,
        );
        self.ctx.spawn_task(crate::consensus::run_consensus_listener(
            engine, cancel_rx, shutdown_rx, rx_propose, rx_commit,
        ));
        // The acceptor collector (row A, C2) — its own task, so its fsyncs never delay a vote.
        let (collector_tx, collector_rx) = tokio::sync::oneshot::channel::<()>();
        self.ctx.spawn_task(crate::consensus::run_acceptor_collector(
            make_consensus_engine_ctx(&self.ctx, false, false, 0, None),
            collector_rx, self.ctx.shutdown_tx.subscribe(),
        ));
        ConsensusListenerHandle { _cancel: cancel_tx, _cancel_collector: collector_tx }
    }

    // ── Consistent overlay ───────────────────────────────────────────────────

    /// Consensus-durable write: runs a ballot-voting round before committing.
    ///
    /// Broadcasts a `Propose` message, waits for `floor(N/2)+1` peer votes, then
    /// writes the value to `consensus/committed/consistent/{key}` (durable, anti-entropy-
    /// synced to all nodes) and to the raw gossip KV key.
    ///
    /// **Guarantee: single-decree agreement on a stable roster, not linearizability.** Since 2.30.0
    /// a proposer asks a quorum what it has accepted before proposing (the prepare phase), so two
    /// concurrent callers do not both return `Ok(())` for different values when their quorums
    /// intersect: the second adopts the first's value, and is told `Superseded`. Across an electorate
    /// change, or against proposers older than 2.30.0, that is not guaranteed — guide 04
    /// § *Changing an electorate*. `consistent_get` is a local read and may lag the cluster-wide
    /// committed value by up to one anti-entropy round.
    ///
    /// **Suitable for:** leader election, distributed locks, single-writer coordinator
    /// patterns where "only one writer should commit first" is sufficient. Use ballot-based
    /// fencing tokens (see `distributed_lock`) to protect downstream consumers from
    /// lower-ballot writers.
    ///
    /// **Not suitable for:** read-after-write guarantees without polling. After calling
    /// `consistent_set`, callers on other nodes should poll `consistent_get` until the
    /// expected value appears (usually within one gossip round).
    ///
    /// Use [`KvHandle::set`](crate::KvHandle::set) for ordinary eventually-consistent writes.
    #[tracing::instrument(level = "debug", skip(self, key, value), fields(node = %self.ctx.node_id))]
    pub async fn consistent_set(
        &self,
        key:   impl Into<Arc<str>>,
        value: impl Into<Bytes>,
    ) -> Result<(), ConsistencyError> {
        let key: Arc<str> = key.into();
        let value: Bytes   = value.into();
        let slot = format!("consistent/{key}");

        match self.exclusive_propose(&slot, value.clone(), ConsensusConfig::default()).await {
            ConsensusResult::Committed { .. } => {
                kv_set(&self.ctx, key, value);
                Ok(())
            }
            ConsensusResult::Timeout { ballots_tried, .. } =>
                Err(ConsistencyError::Timeout { ballots_tried }),
            // ER29: the verbs read an already-decided slot as they read a superseded one (`try_lock` relies on it).
            ConsensusResult::Superseded { .. } | ConsensusResult::AlreadyDecided { .. } =>
                Err(ConsistencyError::Superseded),
            ConsensusResult::TopologyUnsatisfied { .. } =>
                Err(ConsistencyError::TopologyUnsatisfied),
            // Cluster scope has no roster to be empty, so this is unreachable today — but the arm
            // fails closed rather than falling through to success, which is the whole reason the
            // enum became `#[non_exhaustive]`.
            ConsensusResult::ElectorateUnavailable { observed_members, declared_min, .. } =>
                Err(ConsistencyError::ElectorateUnavailable { observed_members, declared_min }),
            ConsensusResult::NotAMember { group, .. } => Err(ConsistencyError::NotAMember { group }),
            ConsensusResult::ElectorateNotGoverned { group, .. } => Err(ConsistencyError::ElectorateNotGoverned { group }),
            ConsensusResult::ElectorateStale { group, epoch, seen_epoch, .. } => Err(ConsistencyError::ElectorateStale { group, epoch, seen_epoch }),
            ConsensusResult::ElectorateMismatch { group, detail, .. } => Err(ConsistencyError::ElectorateMismatch { group, detail }),
            ConsensusResult::ClockApart { detail, .. } => Err(ConsistencyError::ClockApart { detail }),
        }
    }

    /// **Propose an exclusive outcome where the fleet decides them** — marked safety-sensitive, and decided
    /// in the cluster-scoped exclusive verbs' electorate (`consistent_set`, `distributed_lock` use it): the fleet's
    /// exclusive-default electorate group when one is declared — a fleet record, so every node agrees —
    /// the whole cluster otherwise (P2, `docs/design/consensus-electorate.md` §8). A local
    /// `consensus_electorate` that disagrees with the fleet is refused `ElectorateMismatch`.
    pub async fn exclusive_propose(&self, slot: &str, value: Bytes, config: ConsensusConfig) -> ConsensusResult {
        outcome(self.propose_exclusively(slot, value, config).await)
    }

    async fn propose_exclusively(&self, slot: &str, value: Bytes, config: ConsensusConfig) -> Proposed {
        let config = ConsensusConfig { safety_sensitive: true, ..config };
        match crate::agent::electorate::exclusive_electorate(&self.ctx) {
            Ok(Some(group)) => self.propose_to_group(&group, slot, value, config).await,
            Ok(None) => self.propose_to_cluster(slot, value, config).await,
            Err(detail) => Err(ConsensusResult::ElectorateMismatch {
                slot: Arc::from(slot), group: None, detail: Arc::from(detail.as_str()),
            }),
        }
    }

    /// [`exclusive_propose`](Self::exclusive_propose), answering with a receipt — what a companion deciding an
    /// exclusive outcome uses (`mycelium-commitment`'s linearizable award, P2).
    pub async fn exclusive_propose_receipt(
        &self,
        slot:   &str,
        value:  Bytes,
        config: ConsensusConfig,
    ) -> Result<crate::CommitReceipt, crate::CommitError> {
        receipt_from(self.propose_exclusively(slot, value, config).await)
    }

    /// Read the latest ballot-committed value for `key` visible to this node.
    ///
    /// Checks `consensus/committed/consistent/{key}` first (written on quorum commit
    /// and anti-entropy-synced to all nodes); falls back to the raw gossip KV key.
    ///
    /// **Not a read quorum.** Returns whatever has anti-entropy-propagated to this node,
    /// which may lag the cluster-wide committed value by up to one gossip round.
    /// The staleness bound is `GossipConfig::anti_entropy_interval_secs` (default 30 s);
    /// on a healthy cluster, propagation typically completes in well under one second.
    /// For read-after-write guarantees, poll until the expected value appears.
    pub fn consistent_get(&self, key: &str) -> Option<Bytes> {
        crate::consensus::live_committed_value(&self.ctx.kv_state, &format!("consistent/{key}"))
            .or_else(|| kv_get(&self.ctx, key))
    }

    /// The [distributed lock **service**](super::LockService) — blocking acquire, scoped critical
    /// sections, and the when-to-use guidance — over this handle's [`distributed_lock`](Self::distributed_lock).
    ///
    /// `distributed_lock` is the raw try-lock; `locks()` is the ergonomic layer most callers want.
    pub fn locks(&self) -> super::LockService {
        super::LockService { ctx: std::sync::Arc::clone(&self.ctx) }
    }

    /// Acquire a named distributed lock via cluster consensus.
    ///
    /// A **leased, mutually-exclusive** lock: exactly one holder cluster-wide until it releases
    /// (drop / [`release`](LockGuard::release)) or `ttl` elapses (the lock auto-expires — the
    /// commit carries a consensus lease). The returned [`LockGuard::token`] is a monotonic fencing
    /// token for resource-side checks.
    ///
    /// Coarse-grained by design (a consensus round per acquire, ~1 s to let the commit converge) —
    /// suited to leader election, shard/config ownership, not high-rate fine-grained locking.
    ///
    /// One try. While others try for the same free lock it lets the one that is ahead finish, for at most 1 s in all, and pauses up to 0.25 s before each of its two further ballots.
    ///
    /// Returns [`ConsistencyError::Superseded`] if another holder won the lock (or a live lease is
    /// held elsewhere), and [`ConsistencyError::ExpiredBeforeGrant`] if this call won it after `ttl` had already passed. #164: the pre-2026-07-10 implementation returned on the *local* optimistic
    /// commit (no mutual exclusion under a race) and its release tombstoned the wrong key (locks
    /// were permanently unreleasable) — both fixed here via the converged-holder discipline (#151).
    #[tracing::instrument(level = "debug", skip(self), fields(node = %self.ctx.node_id))]
    pub async fn distributed_lock(
        &self,
        name: &str,
        ttl:  Duration,
    ) -> Result<LockGuard, ConsistencyError> {
        let mut acquiring = self.acquiring(name);
        let guard = self.acquire(&mut acquiring, ttl, crate::consensus::SINGLE_TRY_RIVAL_WAIT).await.map_err(|refused| refused.error)?;
        acquiring.granted();
        Ok(guard)
    }

    /// Begin an acquire of the lock `name`: one [`Acquiring`] for all its tries.
    pub(crate) fn acquiring(&self, name: &str) -> Acquiring {
        self.acquiring_of(name, self.lock_value())
    }

    pub(crate) fn acquiring_of(&self, name: &str, value: Bytes) -> Acquiring {
        Acquiring { ctx: Arc::clone(&self.ctx), name: name.to_string(), slot: format!("lock/{name}"), value, tries: Vec::new(), over: false }
    }

    /// A lock acquire's value, `{holder}:{nonce}` (#164). Expiry is the consensus commit-*lease*, not a JSON
    /// `expires_ms` field: the old field was never enforced (the lock never expired). The per-acquire nonce makes each
    /// guard's value unique, so release can tell this acquisition apart from any later one (even the same node
    /// re-acquiring after its lease lapsed).
    pub(crate) fn lock_value(&self) -> Bytes {
        Bytes::from(format!("{}:{:016x}", self.ctx.node_id, lock_nonce()).into_bytes())
    }

    /// One try of `acquiring`, which waits at most `rival_wait` for other acquirers (`ConsensusConfig::rival_wait`). Every
    /// try of one acquire carries its one value: a rival may still commit an earlier try's envelope, and the next try
    /// then renews its own lock instead of waiting out its own lease as a stranger's.
    pub(crate) async fn acquire(&self, acquiring: &mut Acquiring, ttl: Duration, rival_wait: Duration) -> Result<LockGuard, NotAcquired> {
        let (slot, value) = (acquiring.slot.clone(), acquiring.value.clone());
        let cfg = ConsensusConfig {
            rival_wait,
            // Rounded **up** (review D4): the lease must not end before the holder's monotonic
            // deadline (`started + ttl`), which a 1.9 s TTL leased as 1 s did by ~0.9 s.
            committed_lease_secs: Some(lease_secs_ceil(ttl)),
            ..ConsensusConfig::default()
        };

        let started = mycelium_core::sim_seam::mono_instant();
        // #1116: hear whether this node's own acceptor accepts this acquire's envelope (the refusal path's evidence).
        let watch = crate::consensus::OwnClaimWatch::new(&self.ctx.own_claim_watch, &slot, &value);
        let result = self.exclusive_propose(&slot, value.clone(), cfg).await;
        acquiring.tried(watch.claimed_token(), started);
        let acquired = match result {
            ConsensusResult::Committed { .. } => acquiring.guard_after_commit(started, ttl).await,
            // #1116: a proposal that did not commit may still have decided this acquire's own envelope — a
            // rival's phase 1 adopts what this node accepted and commits it under the rival's ballot. The
            // slot then names this node, and an `Err` here would leave the lock held by nobody for its TTL.
            ConsensusResult::Timeout { ballots_tried, .. } =>
                match acquiring.guard_after_refusal(watch.claimed_token(), started, ttl).await {
                    Some(granted) => granted,
                    None => Err(ConsistencyError::Timeout { ballots_tried }),
                },
            // ER29: the verbs read an already-decided slot as they read a superseded one (`try_lock` relies on it) —
            // unless the decision is this acquire's own (#1116).
            ConsensusResult::Superseded { .. } | ConsensusResult::AlreadyDecided { .. } =>
                match acquiring.guard_after_refusal(watch.claimed_token(), started, ttl).await {
                    Some(granted) => granted,
                    None => Err(ConsistencyError::Superseded),
                },
            ConsensusResult::TopologyUnsatisfied { .. } =>
                Err(ConsistencyError::TopologyUnsatisfied),
            // Nothing was proposed. Reading the slot here would hand back a *stale* winner from an
            // earlier, differently-constituted election — the failure mode this whole change is
            // about, one level down.
            ConsensusResult::ElectorateUnavailable { observed_members, declared_min, .. } =>
                Err(ConsistencyError::ElectorateUnavailable { observed_members, declared_min }),
            ConsensusResult::NotAMember { group, .. } => Err(ConsistencyError::NotAMember { group }),
            ConsensusResult::ElectorateNotGoverned { group, .. } => Err(ConsistencyError::ElectorateNotGoverned { group }),
            ConsensusResult::ElectorateStale { group, epoch, seen_epoch, .. } => Err(ConsistencyError::ElectorateStale { group, epoch, seen_epoch }),
            ConsensusResult::ElectorateMismatch { group, detail, .. } => Err(ConsistencyError::ElectorateMismatch { group, detail }),
            ConsensusResult::ClockApart { detail, .. } => Err(ConsistencyError::ClockApart { detail }),
        };
        acquired.map_err(|error| NotAcquired { contended: matches!(error, ConsistencyError::Timeout { .. }) && watch.contended(), error })
    }

    /// Elect a leader for `group` via consensus.
    ///
    /// If this node wins, returns its own `NodeId`. If another node committed first,
    /// reads the winner from the committed KV slot and returns it.
    ///
    /// **Leased** (since 2.32.0, row A C1): the leadership lapses
    /// [`DEFAULT_LEADER_LEASE`](crate::DEFAULT_LEADER_LEASE) (30 s) after its commit unless the
    /// leader calls again — re-electing while live renews it — so a dead leader is not reported for
    /// ever. Step down with [`release_leadership`](Self::release_leadership); ask for a different
    /// term, or for permanence, with [`elect_leader_with`](Self::elect_leader_with).
    pub async fn elect_leader(&self, group: &str) -> Result<NodeId, ConsistencyError> {
        self.elect_leader_receipt(group).await.map(|l| l.leader)
    }

    /// Elect a leader for `group`, returning a [`Leadership`](crate::Leadership) that **names the rung it reached**
    /// and carries a fencing token.
    ///
    /// Prefer this over [`elect_leader`](Self::elect_leader), which returns a bare `NodeId` and so
    /// cannot distinguish *"a quorum chose me"* ([`LeadershipBasis::Decided`](crate::LeadershipBasis::Decided)) from
    /// *"this is what my replica currently says"* ([`LeadershipBasis::Observed`](crate::LeadershipBasis::Observed)).
    /// That distinction decides whether two callers can act as leader at once, which is exactly the thing a caller
    /// wanted to know and the old signature could not express.
    ///
    /// ## What a success means, and what it does not
    ///
    /// `Decided` is the strongest rung the protocol offers: a quorum of the electorate voted for
    /// this value at this ballot, **bound to it by digest**, and no other value can have been
    /// committed at that ballot. `Observed` means only that this node's replica holds a converged
    /// value — sound for *following* a leader, and not evidence the cluster agrees right now.
    ///
    /// **Neither rung is an exclusive grant that stays true.** Leadership can be superseded at any
    /// later ballot, and no coordinator-free protocol can promise otherwise; the honest instrument
    /// for exclusivity is to **fence on [`Leadership::epoch`](crate::Leadership::epoch) at the resource**, which is
    /// monotonic across successive holders. LWW can decide which *record* survives; it cannot undo work two callers
    /// each performed after being told they had won.
    ///
    /// ## Convergence is observed, not assumed
    ///
    /// This used to sleep a fixed second and then read the local slot, which the replay inventory
    /// already flagged as *"the one whose duration is a correctness assumption"*. It now **polls**
    /// until the slot holds a value, bounded by the same budget — so a fast cluster answers
    /// immediately, a slow one still gets its second, and the answer is a value that was actually
    /// there rather than one a timer hoped for. Lengthening a sleep only changes how often the
    /// difference is visible.
    ///
    /// ## How long it holds
    ///
    /// Leased for [`DEFAULT_LEADER_LEASE`](crate::DEFAULT_LEADER_LEASE) — see
    /// [`elect_leader`](Self::elect_leader) and [`elect_leader_with`](Self::elect_leader_with).
    pub async fn elect_leader_receipt(
        &self,
        group: &str,
    ) -> Result<crate::agent::overlay_consistent::Leadership, ConsistencyError> {
        self.elect_leader_with(group, crate::agent::overlay_consistent::LeaderTerm::default()).await
    }

    /// [`elect_leader_receipt`](Self::elect_leader_receipt) with an explicit
    /// [`LeaderTerm`](crate::LeaderTerm): a lease of your choosing, or — by explicit opt-in — a
    /// permanent leadership, the pre-2.32.0 behaviour (row A, C1).
    ///
    /// A leased leadership is renewed by calling again while it is live (the same value re-commits
    /// and refreshes the lease); call every `lease / 3` or so. Once it lapses — the leader died, or
    /// stopped renewing — the slot reopens and the next election decides afresh, setting the lapsed
    /// leader's acceptance aside. **Act as the leader until [`Leadership::deadline`](crate::Leadership::deadline)**, not for a
    /// term counted from this call: the lease can be one an earlier call began. A permanent leadership never lapses: if its leader dies it is
    /// reported until someone [releases](Self::release_leadership) it, which only the leader can.
    pub async fn elect_leader_with(
        &self,
        group: &str,
        term:  crate::agent::overlay_consistent::LeaderTerm,
    ) -> Result<crate::agent::overlay_consistent::Leadership, ConsistencyError> {
        use crate::agent::overlay_consistent::{Leadership, LeadershipBasis};

        let slot  = format!("leader/{group}");
        let value = Bytes::from(self.ctx.node_id.to_string().into_bytes());

        // Read the AUTHORITATIVE leader from the converged slot — never assume "I committed → I
        // won". Carries the fencing token and the end of the lease that was decided.
        let started = mycelium_core::sim_seam::mono_instant();
        let leadership = |this: &Self, decided: crate::consensus::LiveDecision| -> Option<Leadership> {
            let leader = std::str::from_utf8(&decided.value).ok()?.parse::<NodeId>().ok()?;
            Some(Leadership::read(leader, &decided, &this.ctx.node_id, started, term))
        };
        let read_slot = |this: &Self| -> Option<Leadership> {
            leadership(this, crate::consensus::live_decision(&this.ctx.kv_state, &slot)?)
        };

        // `Decided` is this node's own count of votes (`LeadershipBasis`): a leadership another proposer carried through is
        // read from the slot, and `Observed`.
        let cfg = ConsensusConfig { committed_lease_secs: term.lease_secs(), counted_here: true, ..ConsensusConfig::default() };
        let watch = crate::consensus::OwnClaimWatch::new(&self.ctx.own_claim_watch, &slot, &value);
        match self.group_propose(group, &slot, value.clone(), cfg).await {
            ConsensusResult::Committed { .. } => {
                // #164 class: an optimistic `Committed` is NOT mutually exclusive on its own — the
                // binding and one-vote-per-ballot rules are what make it decisive, and the
                // converged slot is still the authority on *which* value survived. Poll for it
                // rather than sleeping a fixed second and hoping.
                let decided = self.await_converged_slot(&read_slot).await;
                match decided {
                    // Our value survived: a quorum chose it, so this is the strongest rung.
                    Some(l) if l.leader == self.ctx.node_id => Ok(Leadership { basis: LeadershipBasis::Decided, ..l }),
                    // Someone else's did: we are reporting what we see, not what we decided.
                    Some(l) => Ok(l),
                    None if crate::consensus::won_too_late(&self.ctx, &slot, &value) => Err(ConsistencyError::ExpiredBeforeGrant),
                    None => Err(ConsistencyError::Superseded),
                }
            }
            ConsensusResult::Superseded { .. } | ConsensusResult::AlreadyDecided { .. } =>
                // Another member's acceptor can say that the slot is decided before the decision's record is here (#882), and
                // which value it is: an earlier leader's record that comes first is not the winner's (#1201's review).
                crate::consensus::live_decision_told(&self.ctx, &slot, watch.told()).await
                    .and_then(|decided| leadership(self, decided)).ok_or(ConsistencyError::Superseded),
            ConsensusResult::Timeout { ballots_tried, .. } =>
                Err(ConsistencyError::Timeout { ballots_tried }),
            ConsensusResult::TopologyUnsatisfied { .. } =>
                Err(ConsistencyError::TopologyUnsatisfied),
            // Nothing was proposed. Reading the slot here would hand back a *stale* winner from an
            // earlier, differently-constituted election — the failure mode this whole change is
            // about, one level down.
            ConsensusResult::ElectorateUnavailable { observed_members, declared_min, .. } =>
                Err(ConsistencyError::ElectorateUnavailable { observed_members, declared_min }),
            ConsensusResult::NotAMember { group, .. } => Err(ConsistencyError::NotAMember { group }),
            ConsensusResult::ElectorateNotGoverned { group, .. } => Err(ConsistencyError::ElectorateNotGoverned { group }),
            ConsensusResult::ElectorateStale { group, epoch, seen_epoch, .. } => Err(ConsistencyError::ElectorateStale { group, epoch, seen_epoch }),
            ConsensusResult::ElectorateMismatch { group, detail, .. } => Err(ConsistencyError::ElectorateMismatch { group, detail }),
            ConsensusResult::ClockApart { detail, .. } => Err(ConsistencyError::ClockApart { detail }),
        }
    }

    /// **Step down**: release this node's leadership of `group` (row A, C1).
    ///
    /// Writes the leadership slot's lifecycle record as *released* at the ballot it was decided at,
    /// so every node reads the group as leaderless, the next election sets this node's acceptance
    /// aside rather than re-electing it, and a late COMMIT of it is stale. Works for a leased and a
    /// permanent leadership alike, and the release is **on stable storage** when this returns `true`
    /// (a permanent leadership has no lease to fall back on if a crash forgot it).
    ///
    /// Returns `false` — and writes nothing — when the live leader this node sees is not itself, when
    /// the slot's lifecycle record names a newer decision, or when a leased leadership's record here is
    /// behind a higher decided ballot (retry once the newer record arrives); and `false` when the
    /// release did not reach the WAL (it is then applied and gossiped only). A permanent leadership
    /// re-committed at a higher ballot by a node with a stale view is released at that ballot.
    ///
    /// **`true` means the release was written, not that this node will stay out of office:** a
    /// renewal this node already has in flight (`elect_leader` called concurrently) commits at a
    /// ballot above the released one and makes it leader again for another term. Stop renewing
    /// before releasing.
    pub async fn release_leadership(&self, group: &str) -> bool {
        let value = Bytes::from(self.ctx.node_id.to_string().into_bytes());
        crate::consensus::release_decision_durable(&self.ctx, &format!("leader/{group}"), &value).await
            == crate::consensus::ReleaseOutcome::Released
    }

    /// Collect acceptor state whose decision is over — what each consensus listener does on its
    /// collection tick (`ConsensusEngine::collect_finished`, row A C2). For tests.
    #[cfg(test)]
    pub(crate) async fn collect_finished_acceptor_state(&self) -> usize {
        make_consensus_engine_ctx(&self.ctx, false, false, 0, None).collect_finished().await
    }

    /// Poll for the committed slot to hold a value, bounded by the convergence budget.
    ///
    /// Replaces `sleep(1s); read`. The budget is unchanged — what changes is that the answer is a
    /// value that was **observed to be there**, at whatever moment it arrived, rather than whatever
    /// happened to be present when a timer fired. A fast cluster answers in milliseconds; a slow
    /// one still gets its full second before giving up.
    async fn await_converged_slot(
        &self,
        read: &impl Fn(&Self) -> Option<crate::agent::overlay_consistent::Leadership>,
    ) -> Option<crate::agent::overlay_consistent::Leadership> {
        const BUDGET_MS: u64 = 1000;
        const STEP_MS:   u64 = 25;
        let mut waited = 0;
        loop {
            if let Some(found) = read(self) { return Some(found); }
            if waited >= BUDGET_MS { return None; }
            // Through the timer seam, so a replay can run this at 0, at the step, or longer —
            // the same treatment the fixed sleep had (`elect/converge`).
            mycelium_core::sim_seam::sleep_ms("elect/converge", STEP_MS).await;
            waited += STEP_MS;
        }
    }
}

/// A TTL as whole lease seconds, **rounded up**, at least 1 — so a lease never ends before the holder's
/// own deadline (review D4).
pub(crate) fn lease_secs_ceil(ttl: Duration) -> u64 {
    u64::try_from(ttl.as_millis().div_ceil(1000)).unwrap_or(u64::MAX).max(1)
}

/// **One acquire of a lock, over all its tries.** They carry one value, so whichever try's envelope is decided, by this
/// node or by a rival that adopted it, the lock is this acquire's. Every guard is made here
/// ([`guard_after_commit`](Self::guard_after_commit)): for [`ConsensusHandle::distributed_lock`], `LockService::lock` and the
/// gateway's lock route.
///
/// **Dropped without a guard, it releases what it won**: an acquire that gave up, or whose caller went away, may have been
/// decided meanwhile, and the lock would be held by nobody for the whole lease. It releases what this node sees decided
/// at that moment; an envelope a rival carries through later still holds the lock until its lease ends.
pub(crate) struct Acquiring {
    ctx:   Arc<TaskCtx>,
    name:  String,
    slot:  String,
    value: Bytes,
    /// The token of each envelope this node's own acceptor accepted for this acquire, and when the try that built it began.
    tries: Vec<(u64, std::time::Instant)>,
    /// A guard was issued, and releases the lock itself.
    over:  bool,
}

impl Acquiring {
    #[cfg(any(test, feature = "gateway"))]
    pub(crate) fn value(&self) -> &Bytes { &self.value }

    #[cfg(feature = "gateway")]
    pub(crate) fn slot(&self) -> &str { &self.slot }

    /// A try that began at `started` ended, its own acceptor having last accepted the envelope of `token`. A later try can
    /// accept an earlier one's envelope again: its lease still began with the earlier.
    pub(crate) fn tried(&mut self, token: Option<u64>, started: std::time::Instant) {
        if let Some(token) = token && self.tries.iter().all(|(t, _)| *t != token) { self.tries.push((token, started)); }
    }

    /// The guard is the caller's.
    pub(crate) fn granted(&mut self) { self.over = true; }

    /// This acquire's live decision, if the slot shows one.
    fn decided(&self) -> Option<crate::consensus_life::Envelope> {
        match crate::consensus_life::read_slot(&self.ctx.kv_state, &self.slot, mycelium_core::sim_seam::wall_now_ms()) {
            crate::consensus_life::SlotView::Top(top)
                if !top.ended && top.env.proposer == self.ctx.node_id && top.value.as_ref() == Some(&self.value) => Some(top.env),
            _ => None,
        }
    }

    /// The value is this acquire's alone, so a decision of it that has lapsed is nobody else's.
    fn won_too_late(&self) -> bool { crate::consensus::won_too_late(&self.ctx, &self.slot, &self.value) }

    /// The monotonic instant by which the holder of `env` must stop. **The lease is the decided envelope's**, and a later
    /// try's phase 1 may have adopted and committed an earlier try's: so it is counted from the try that built it, and never
    /// runs past the lease's end on the clock its readers judge it by.
    fn deadline(&self, env: &crate::consensus_life::Envelope, started: std::time::Instant, ttl: Duration) -> std::time::Instant {
        let began = self.tries.iter().find(|(token, _)| *token == env.token).map_or(started, |(_, began)| *began);
        crate::consensus::lease_deadline(Some((began, ttl)), env.expires_at_ms()).unwrap_or(began + ttl)
    }

    /// After a lock's proposal committed: the guard, if the decision is ours (row A). Polls (bounded by the old fixed
    /// second, through the replay seam's `lock/converge` stream) until this node's top decision record for the slot is a live
    /// decision of this acquire; the token is the decision's; the monotonic deadline is [`deadline`](Self::deadline), and
    /// a guard is never issued past it (review finding 4) — `ExpiredBeforeGrant` then, and the decision is released.
    pub(crate) async fn guard_after_commit(&self, started: std::time::Instant, ttl: Duration) -> Result<LockGuard, ConsistencyError> {
        const BUDGET_MS: u64 = 1000;
        const STEP_MS:   u64 = 25;
        let mut waited = 0;
        let env = loop {
            if let Some(env) = self.decided() { break env; }
            if self.won_too_late() { return Err(ConsistencyError::ExpiredBeforeGrant); }
            if waited >= BUDGET_MS { return Err(ConsistencyError::Superseded); }
            mycelium_core::sim_seam::sleep_ms("lock/converge", STEP_MS).await;
            waited += STEP_MS;
        };
        let guard = LockGuard {
            ctx:      Arc::clone(&self.ctx),
            name:     Arc::from(self.name.as_str()),
            token:    env.token,
            deadline: self.deadline(&env, started, ttl),
            env,
            released: false,
        };
        if guard.is_expired() {
            drop(guard);
            return Err(ConsistencyError::ExpiredBeforeGrant);
        }
        Ok(guard)
    }

    /// After a lock's proposal ended **without** `Committed` (`Timeout`, `Superseded` or `AlreadyDecided`): the guard, if
    /// the slot was decided for **this acquire's own envelope** after all (#1116), and `None` otherwise — the caller then
    /// reports the result it had. 
    ///
    /// How a proposal that did not commit can still win: this node accepted its own envelope at some ballot, its ballots
    /// were then spent, and a rival's phase 1 adopted that acceptance (accepted-value preservation) and committed it under
    /// the rival's ballot. The record keeps the original proposer, value and token, so the slot names this node while its
    /// caller would be told it failed, and every acquirer is `Superseded` until the lease ends.
    ///
    /// **The evidence is local first** (review round 1, M1). `own_token` is the token of the envelope **this node's own
    /// acceptor memory** accepted for this acquire ([`OwnClaimWatch`](crate::consensus::OwnClaimWatch)) — `None` when the
    /// proposal never reached its own phase 2, and then there is no grant and nothing is read. Only with it is the slot
    /// read ([`read_slot`](crate::consensus_life::read_slot)), and the grant needs its live top decision to carry this
    /// node as proposer, `value` (this acquire's nonce) and `own_token`.
    ///
    /// **What it does not prove.** `consensus/life/` records are not signed (`docs/wiki/dev/owner-signed-records.md`), and
    /// the envelope this node proposed — value, token and all — travels inline in its proposal, so a member that heard it
    /// can write a byte-identical record at a ballot above the legitimate winner's. This door then grants, and two nodes
    /// hold the lock. Before #1116 a grant needed this node to collect a quorum (`Committed`); this door widens what a
    /// forged record can do, narrowed to acquires whose own acceptor accepted their envelope. Exclusivity remains enforced
    /// at the resource, by the fencing token.
    ///
    /// The rival's commit may land just after the ballots are spent, so with `own_token` the read is polled, bounded by
    /// the same second [`guard_after_commit`](Self::guard_after_commit) waits, through the replay seam's `lock/converge` stream; it stops at once
    /// when the top is a live decision that is not this acquire's.
    pub(crate) async fn guard_after_refusal(
        &self,
        own_token: Option<u64>,
        started:   std::time::Instant,
        ttl:       Duration,
    ) -> Option<Result<LockGuard, ConsistencyError>> {
        const BUDGET_MS: u64 = 1000;
        const STEP_MS:   u64 = 25;
        // Never accepted locally: no evidence of this node's own, so no grant — and no read (`try_lock` stays immediate).
        let own_token = own_token?;
        let mut waited = 0;
        loop {
            if let crate::consensus_life::SlotView::Top(top) = crate::consensus_life::read_slot(
                    &self.ctx.kv_state, &self.slot, mycelium_core::sim_seam::wall_now_ms())
                && !top.ended {
                    if top.env.proposer == self.ctx.node_id && top.value.as_ref() == Some(&self.value) && top.env.token == own_token {
                        break;
                    }
                    return None; // a live decision that is not this try's: polling will not change it
                }
            if self.won_too_late() { return Some(Err(ConsistencyError::ExpiredBeforeGrant)); }
            if waited >= BUDGET_MS { return None; }
            mycelium_core::sim_seam::sleep_ms("lock/converge", STEP_MS).await;
            waited += STEP_MS;
        }
        Some(self.guard_after_commit(started, ttl).await)
    }
}

impl Drop for Acquiring {
    fn drop(&mut self) {
        if !self.over && let Some(env) = self.decided() {
            crate::consensus::release_envelope_try(&self.ctx, &self.slot, &env);
        }
    }
}

/// A lock acquire's nonce — the `{holder}:{nonce}` value's second half, which tells this acquire's decision apart
/// from any other (#1116 review round 1, M1). **Not a secret**: the value travels inline in the proposal, so every
/// member that hears it holds it. Drawn from the operating system's cryptographic source when it is built in (`tls`,
/// `sim_seam::os_random_u64`), through [`sim_seam::input`] so a recording keeps it and a replay supplies it, so it
/// cannot be predicted ahead of the broadcast; otherwise, or if the source fails, from the replay seam's `lock/nonce`
/// stream (not cryptographic), as before.
///
/// [`sim_seam::input`]: mycelium_core::sim_seam::input
pub(crate) fn lock_nonce() -> u64 {
    #[cfg(feature = "tls")]
    {
        let drawn = mycelium_core::sim_seam::input("lock/nonce", "os_random_u64", || match mycelium_core::sim_seam::os_random_u64() {
            Ok(v) => format!("{v:016x}"),
            Err(e) => format!("unavailable: {e}"),
        });
        if drawn.len() == 16 && let Ok(v) = u64::from_str_radix(&drawn, 16) {
            return v;
        }
    }
    mycelium_core::sim_seam::rng_u64_from("lock/nonce", 0)
}

// ── Unit tests ────────────────────────────────────────────────────────────────

#[cfg(test)]
mod tests {
    use bytes::Bytes;
    use crate::{GossipAgent, GossipConfig, NodeId};
    use super::ConsistencyError;

    fn alloc_port() -> u16 { crate::test_util::alloc_port() }

    async fn make_agent(port: u16, peers: &[u16]) -> GossipAgent {
        let id = NodeId::new("127.0.0.1", port).unwrap();
        let mut cfg = GossipConfig::default();
        cfg.bind_address = "127.0.0.1".parse().unwrap();
        cfg.bind_port = port;
        cfg.bootstrap_peers = peers.iter().map(|p| NodeId::new("127.0.0.1", *p).unwrap()).collect();
        let a = GossipAgent::new(id, cfg);
        a.start().await.unwrap();
        a
    }

    #[tokio::test]
    async fn test_consistent_set_single_node_succeeds() {
        let a = make_agent(alloc_port(), &[]).await;
        let r = a.consensus().consistent_set("cfg/solo", Bytes::from_static(b"ok")).await;
        assert!(r.is_ok(), "single-node consistent_set should succeed: {r:?}");
        assert_eq!(a.consensus().consistent_get("cfg/solo").as_deref(), Some(b"ok".as_slice()));
        a.shutdown().await;
    }

    #[tokio::test]
    async fn test_consistent_set_timeout_unreachable_quorum() {
        use crate::consensus::ConsensusConfig;
        let p   = alloc_port();
        let id  = NodeId::new("127.0.0.1", p).unwrap();
        let mut cfg = GossipConfig::default();
        cfg.bind_address = "127.0.0.1".parse().unwrap();
        cfg.bind_port = p;
        let a = GossipAgent::new(id, cfg);
        a.start().await.unwrap();

        let custom = ConsensusConfig { quorum_size: 2, max_ballots: 1, ..ConsensusConfig::default() };
        match a.consensus().cluster_propose("test/slot", Bytes::from_static(b"x"), custom).await {
            crate::consensus::ConsensusResult::Timeout { .. } => {}
            other => panic!("expected Timeout, got {other:?}"),
        }
        a.shutdown().await;
    }

    #[allow(dead_code)]
    fn _assert_consistency_error_variants() {
        let _ = ConsistencyError::Superseded;
        let _ = ConsistencyError::TopologyUnsatisfied;
    }

    /// **A partition is labelled `no_voters`, through `propose` itself** (the review of #579). Since 2.30.0
    /// every attempt starts with a prepare phase, so a proposer nobody answers ends there; labelling by
    /// phase called that `promise_short`, and the runbook sends `promise_short` to the upgrade. Here one
    /// node demands a quorum of two, so no other acceptor can answer — and the label must say so.
    #[cfg(feature = "metrics")]
    #[tokio::test(flavor = "current_thread")]
    async fn a_proposer_nobody_answers_times_out_as_no_voters() {
        use crate::consensus::{ConsensusConfig, ConsensusResult};
        use std::sync::{Arc as A, Mutex};

        // Records the label set of every counter registered on this thread.
        #[derive(Default)]
        struct Labels(A<Mutex<Vec<String>>>);
        impl metrics::Recorder for Labels {
            fn describe_counter(&self, _: metrics::KeyName, _: Option<metrics::Unit>, _: metrics::SharedString) {}
            fn describe_gauge(&self, _: metrics::KeyName, _: Option<metrics::Unit>, _: metrics::SharedString) {}
            fn describe_histogram(&self, _: metrics::KeyName, _: Option<metrics::Unit>, _: metrics::SharedString) {}
            fn register_counter(&self, key: &metrics::Key, _: &metrics::Metadata<'_>) -> metrics::Counter {
                if key.name() == "mycelium_consensus_timeouts_total" {
                    let reason = key.labels().find(|l| l.key() == "reason").map(|l| l.value().to_string());
                    self.0.lock().unwrap().push(reason.unwrap_or_default());
                }
                metrics::Counter::noop()
            }
            fn register_gauge(&self, _: &metrics::Key, _: &metrics::Metadata<'_>) -> metrics::Gauge { metrics::Gauge::noop() }
            fn register_histogram(&self, _: &metrics::Key, _: &metrics::Metadata<'_>) -> metrics::Histogram { metrics::Histogram::noop() }
        }
        let seen = A::new(Mutex::new(Vec::new()));
        let recorder = Labels(A::clone(&seen));
        let _guard = metrics::set_default_local_recorder(&recorder);

        let a = make_agent(alloc_port(), &[]).await;
        let config = ConsensusConfig {
            quorum_size: 2,
            max_ballots: 1,
            phase1_timeout: std::time::Duration::from_millis(200),
            ballot_retry_jitter_ms: 0,
            ..ConsensusConfig::default()
        };
        match a.consensus().cluster_propose("partition/slot", Bytes::from_static(b"v"), config).await {
            ConsensusResult::Timeout { .. } => {}
            other => panic!("expected Timeout, got {other:?}"),
        }
        assert_eq!(*seen.lock().unwrap(), vec!["no_voters".to_string()],
                   "nobody else answered the prepare — a partition, not a promise shortfall");
        a.shutdown().await;
    }

    #[tokio::test]
    async fn test_leased_commit_expires_and_reopens() {
        use crate::consensus::{ConsensusConfig, ConsensusResult};
        let a = make_agent(alloc_port(), &[]).await;
        let c = a.consensus();

        // Commit with a 0-second lease: expires as soon as the wall clock moves.
        let leased = ConsensusConfig { committed_lease_secs: Some(0), ..ConsensusConfig::default() };
        match c.cluster_propose("lease/slot", Bytes::from_static(b"v1"), leased).await {
            ConsensusResult::Committed { .. } => {}
            other => panic!("expected Committed, got {other:?}"),
        }
        tokio::time::sleep(std::time::Duration::from_millis(50)).await;
        assert_eq!(c.consensus_get("lease/slot"), None, "expired lease must read as absent");

        // The slot has reopened: a different value commits (no Superseded), and
        // committing without a lease clears the stale lease entry → permanent.
        match c.cluster_propose("lease/slot", Bytes::from_static(b"v2"), ConsensusConfig::default()).await {
            ConsensusResult::Committed { .. } => {}
            other => panic!("expected Committed on reopened slot, got {other:?}"),
        }
        tokio::time::sleep(std::time::Duration::from_millis(50)).await;
        assert_eq!(
            c.consensus_get("lease/slot").as_deref(), Some(b"v2".as_slice()),
            "permanent re-commit must not be expired by the stale lease entry",
        );
        a.shutdown().await;
    }

    #[tokio::test]
    async fn test_leased_commit_renewal_and_supersession() {
        use crate::consensus::{ConsensusConfig, ConsensusResult};
        let a = make_agent(alloc_port(), &[]).await;
        let c = a.consensus();

        let leased = ConsensusConfig { committed_lease_secs: Some(3600), ..ConsensusConfig::default() };
        match c.cluster_propose("lease/renew", Bytes::from_static(b"leader-a"), leased.clone()).await {
            ConsensusResult::Committed { .. } => {}
            other => panic!("expected Committed, got {other:?}"),
        }
        // Same value while the lease is live: renewal — allowed.
        match c.cluster_propose("lease/renew", Bytes::from_static(b"leader-a"), leased.clone()).await {
            ConsensusResult::Committed { .. } => {}
            other => panic!("expected Committed (renewal), got {other:?}"),
        }
        // Different value while the lease is live: superseded, value unchanged.
        match c.cluster_propose("lease/renew", Bytes::from_static(b"leader-b"), leased).await {
            ConsensusResult::Superseded { .. } => {}
            other => panic!("expected Superseded while lease live, got {other:?}"),
        }
        assert_eq!(c.consensus_get("lease/renew").as_deref(), Some(b"leader-a".as_slice()));

        // Without a lease there is no renewal. The same value is `AlreadyDecided` (ER29; this pin read `Superseded`
        // until then) — not a fresh commit, and not another value's win.
        match c.cluster_propose("perm/slot", Bytes::from_static(b"x"), crate::consensus::ConsensusConfig::default()).await {
            ConsensusResult::Committed { .. } => {}
            other => panic!("expected Committed, got {other:?}"),
        }
        match c.cluster_propose("perm/slot", Bytes::from_static(b"x"), crate::consensus::ConsensusConfig::default()).await {
            ConsensusResult::AlreadyDecided { .. } => {}
            other => panic!("permanent slots must stay commit-once, got {other:?}"),
        }
        a.shutdown().await;
    }

    /// Emit `msg` as a COMMIT until `done` holds, within 15 s. A Cluster signal's local delivery is shed with probability
    /// equal to the kind's queue fill (`ops::deliver_locally`), so one emit right after a consensus round — while the
    /// round's own frames still fill the queues — is not a delivery (#568).
    async fn emit_commit_until(a: &crate::GossipAgent, msg: &crate::consensus::ConsensusMsg, done: impl Fn() -> bool) -> bool {
        use crate::consensus::{consensus_kind, encode_consensus_msg};
        use crate::signal::SignalScope;
        for _ in 0..300 {
            if done() {
                return true;
            }
            let _ = a.mesh().emit(consensus_kind::COMMIT, SignalScope::Cluster, encode_consensus_msg(msg));
            tokio::time::sleep(std::time::Duration::from_millis(50)).await;
        }
        done()
    }

    /// The tripwire on a node with a second COMMIT subscriber that never reads, held `fill` full (0.0 = none).
    ///
    /// Before row B (2.32) admission rolled against the fullest subscriber, so this stalled subscriber shed the
    /// listener's COMMITs too and the case exercised the tripwire under shedding. Since then a subscriber that
    /// never reads loses only its own copies: this case now checks that a stalled co-subscriber does not keep a
    /// forged COMMIT from the listener. Shedding itself — every worker of a kind full — is exercised directly by
    /// `resource_bounds_tests::a_kind_whose_every_worker_is_full_sheds_while_a_tap_reads` (#602's review, finding 5).
    async fn tripwire_case(fill_to: f32) {
        use crate::consensus::{consensus_kind, encode_consensus_msg, ConsensusConfig, ConsensusMsg, ConsensusResult};
        use crate::signal::SignalScope;
        use std::sync::Arc;

        let a = make_agent(alloc_port(), &[]).await;
        let _listener = a.consensus().start_consensus_listener(ConsensusConfig::default());

        match a.consensus().cluster_propose("trip/slot", Bytes::from_static(b"genuine"), ConsensusConfig::default()).await {
            ConsensusResult::Committed { .. } => {}
            other => panic!("expected Committed, got {other:?}"),
        }
        assert_eq!(a.system_stats().commit_conflicts, 0);

        // Load: a COMMIT subscriber that never drains, filled to `fill_to` with junk for a slot nobody holds.
        let kind: Arc<str> = Arc::from(consensus_kind::COMMIT);
        let _stalled = (fill_to > 0.0).then(|| a.task_ctx.signal_handlers.register_with_capacity(Arc::clone(&kind), 1000));
        let junk = ConsensusMsg::CommitTerm { slot: Arc::from("stall/junk"), ballot: 1, envelope: Bytes::from_static(b"j") };
        // The stalled subscriber's own depth, not the kind's fill: since row B (2.32) a subscriber that never
        // reads no longer holds its kind's fill up while the listener's subscriber drains, so `fill_ratio` would
        // never reach `fill_to` here and the loop would spin.
        let stalled_len = || _stalled.as_ref().map_or(0, |r| r.len());
        // Yield between emits so the listener and the gossip shard drain: shedding is for a kind whose every
        // subscriber is full, so the stalled one fills while the others keep up.
        for _ in 0..200_000 {
            if (stalled_len() as f32) >= fill_to * 1000.0 { break; }
            let _ = a.mesh().emit(consensus_kind::COMMIT, SignalScope::Cluster, encode_consensus_msg(&junk));
            tokio::task::yield_now().await;
        }
        assert!((stalled_len() as f32) >= fill_to * 1000.0, "the stalled subscriber never filled to {fill_to}");

        // A forged COMMIT carrying a different value for the live slot: the tripwire fires and does not endorse it.
        // Local emits self-deliver; under load one emit may be shed, so it is repeated until the tripwire sees it.
        // Row A: an upgraded learner judges the decision envelope a `CommitTerm` carries; a newer
        // decision of another identity while the slot is live is the violation.
        let genuine = match crate::consensus_life::read_slot(&a.task_ctx.kv_state, "trip/slot", mycelium_core::sim_seam::wall_now_ms()) {
            crate::consensus_life::SlotView::Top(t) => t.env,
            other => panic!("the genuine decision has a record: {other:?}"),
        };
        let clobber = crate::consensus_life::Envelope::new(
            "trip/slot", Bytes::from_static(b"clobber"), crate::consensus_life::Term::Permanent, 42, a.node_id().clone(), 1);
        let forged = ConsensusMsg::CommitTerm { slot: Arc::from("trip/slot"), ballot: 42, envelope: clobber.encode() };
        let fired = emit_commit_until(&a, &forged, || a.system_stats().commit_conflicts >= 1).await;
        assert!(fired, "tripwire did not fire on conflicting COMMIT (fill {fill_to})");
        // Row A, review D5: counted **and written** — a legitimate handoff whose release marker lags
        // the new holder's COMMIT looks exactly like this (detection, not prevention; a member signing
        // a forged decision is outside CFT).
        assert!(a.task_ctx.kv_state.store.pin().get(crate::consensus_life::record_key("trip/slot", 42).as_str())
            .is_some_and(|e| e.data.is_some()), "the newer decision's record was not written");

        // An idempotent re-COMMIT of the same value is legal and must not trip — checked once it has been seen
        // delivered, so a shed emit cannot pass this vacuously. The baseline is taken once the count is stable: a second
        // forged frame delivered before the tripwire was seen may still be queued (#569's review).
        let mut conflicts = a.system_stats().commit_conflicts;
        for _ in 0..50 {
            tokio::time::sleep(std::time::Duration::from_millis(300)).await;
            let now = a.system_stats().commit_conflicts;
            if now == conflicts {
                break;
            }
            conflicts = now;
        }
        // The top is now the written decision: a re-COMMIT of it (same identity) is not a conflict.
        let _ = &genuine;
        let idempotent = ConsensusMsg::CommitTerm { slot: Arc::from("trip/slot"), ballot: 43, envelope: clobber.encode() };
        let body = encode_consensus_msg(&idempotent);
        // A second subscriber sees what the listener sees (one fan-out, `deliver`), so seeing it here means delivered.
        let mut watch = a.task_ctx.signal_handlers.register_with_capacity(Arc::clone(&kind), 256);
        let mut seen = false;
        for _ in 0..300 {
            let _ = a.mesh().emit(consensus_kind::COMMIT, SignalScope::Cluster, body.clone());
            tokio::time::sleep(std::time::Duration::from_millis(50)).await;
            while let Ok(sig) = watch.try_recv() {
                seen |= sig.payload == body;
            }
            if seen {
                break;
            }
        }
        assert!(seen, "the idempotent COMMIT was never delivered (fill {fill_to})");
        tokio::time::sleep(std::time::Duration::from_millis(300)).await;
        assert_eq!(a.system_stats().commit_conflicts, conflicts, "same-value COMMIT must not count as a conflict");
        a.shutdown().await;
    }

    #[tokio::test]
    async fn test_commit_conflict_tripwire() {
        tripwire_case(0.0).await;
    }

    /// #568: the tripwire test failed once under the strict gate — its one forged COMMIT was shed: when the proposal
    /// returns, the proposer's own COMMIT still sits in the listener's 256-slot queue, so the fill is 1/256 and a single
    /// emit is shed about 0.4% of the time. Here the junk loop drives the COMMIT fill (the max over its subscribers) to
    /// 0.9, so the forged frame's first emit is shed nine times in ten, and later ones at the stalled subscriber's ~0.23;
    /// the test holds because it repeats the emit until the tripwire sees it.
    #[tokio::test]
    async fn the_tripwire_holds_under_a_loaded_signal_queue() {
        tripwire_case(0.9).await;
    }
}
