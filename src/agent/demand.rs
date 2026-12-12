//! Demand-pressure surface (Phase 9 of the locality/topology/capabilities plan).
//!
//! Surfaces "how many want this vs. how many provide it" for a `CapFilter` as
//! a derived view of `req/`, `cap/`, and `gcap/`. No new KV state is created;
//! the library never auto-advertises in response to high demand — that's an
//! application-layer decision (orchestrators, autoscalers, dashboards).

use crate::capability::{CapEntry, Capability, CapFilter, DemandStatus, ReqEntry};
use crate::node_id::NodeId;
use ahash::AHashSet;
use tracing::warn;

use super::capability_ops::{AuthzRead, Door, is_cap_locality_key, now_ms, parse_cap_key_or_warn, past_group_max_age, past_max_age, scan_cap_by_ns_name, scan_prefix_kv_with_ts};
use super::wiring::parse_gcap_key;

/// The distinct filters of the fresh requirements declared for `(ns, name)` — `req/*/{ns}/{name}`, read as
/// [`demand_snapshot`] reads them (the same freshness, the same legacy decoding) — so a reader can ask which
/// *editions* are wanted, not only whether the name is (ER20, R12-02: the provisioner's demand pass chooses the
/// catalogue line that satisfies what was asked for). In no particular order.
pub(super) fn requirement_filters(kv_state: &crate::store::KvState, ns: &str, name: &str) -> Vec<CapFilter> {
    let now = now_ms();
    let mut out: Vec<CapFilter> = Vec::new();
    for (key, bytes, hlc_ts) in scan_cap_by_ns_name(kv_state, "req", ns, name) {
        if parse_cap_key_or_warn("req/", &key).is_none() { continue }
        let Some(req_entry) = ReqEntry::decode(&bytes)
            .or_else(|| CapFilter::decode(&bytes).map(|f| ReqEntry { filter: f, refresh_interval_ms: 60_000 }))
        else { continue };
        if !req_entry.is_fresh(hlc_ts, now) { continue; }
        if !out.contains(&req_entry.filter) {
            out.push(req_entry.filter);
        }
    }
    out
}

/// Computes the current [`DemandStatus`] for `filter`. Deduplicates both
/// demanding nodes and providers — a node contributing to multiple matching
/// groups still counts once, and a node with both a direct match and a group
/// contribution counts once. A provider is counted as `resolve` reads it: fresh,
/// inside the filter's `max_age` (ER35, R10-04) and admitted by the capability-authorization
/// gate (`AuthzRead`; ER35 PR B); a demanding node by its requirement's own freshness — the
/// bound is on advertisements.
pub(super) fn demand_snapshot(
    ctx:    &super::TaskCtx,
    filter: &CapFilter,
    door:   Door,
) -> DemandStatus {
    let kv_state = &ctx.kv_state;
    let read = AuthzRead::new(ctx, door);
    // Demanders: nodes whose req/{node}/{ns}/{name} entry shares the filter's
    // (namespace, name). We don't deep-compare filter contents — the
    // namespace/name pair is the declared "need shape," and that's what we
    // are scoring demand for.
    let now = now_ms();
    let mut demanding: AHashSet<NodeId> = AHashSet::new();
    for (key, bytes, hlc_ts) in scan_cap_by_ns_name(kv_state, "req", &filter.namespace, &filter.name) {
        let Some((node_id, _ns, _name)) = parse_cap_key_or_warn("req/", &key) else { continue };
        let Some(req_entry) = ReqEntry::decode(&bytes)
            .or_else(|| CapFilter::decode(&bytes).map(|f| ReqEntry { filter: f, refresh_interval_ms: 60_000 }))
        else {
            warn!(key = %key, "malformed CapFilter under req/ — peer sent bytes that did not decode");
            continue;
        };
        if !req_entry.is_fresh(hlc_ts, now) { continue; }
        demanding.insert(node_id);
    }

    // Providers: union of direct cap/ matches and gcap/ contributors.
    let mut providers: AHashSet<NodeId> = AHashSet::new();
    for (key, bytes, hlc_ts) in scan_cap_by_ns_name(kv_state, "cap", &filter.namespace, &filter.name) {
        if is_cap_locality_key(&key) { continue; }
        let Some((node_id, _ns, _name)) = parse_cap_key_or_warn("cap/", &key) else { continue };
        let Some(cap_entry) = CapEntry::decode(&bytes)
            .or_else(|| Capability::decode(&bytes).map(|cap| CapEntry { capability: cap, refresh_interval_ms: 60_000 }))
        else {
            warn!(key = %key, "malformed Capability — peer sent bytes that did not decode");
            continue;
        };
        if !cap_entry.is_fresh(hlc_ts, now) || past_max_age(filter, hlc_ts, now) { continue; }
        if filter.matches(&cap_entry.capability) && read.admits(&node_id, &cap_entry.capability) {
            providers.insert(node_id);
        }
    }
    for (key, bytes, hlc_ts) in scan_prefix_kv_with_ts(kv_state, "gcap/") {
        let Some((_group, contributor)) = parse_gcap_key(&key, filter) else { continue };
        let Some(cap_entry) = CapEntry::decode(&bytes)
            .or_else(|| Capability::decode(&bytes).map(|cap| CapEntry { capability: cap, refresh_interval_ms: 60_000 }))
        else {
            warn!(key = %key, "malformed Capability — peer sent bytes that did not decode");
            continue;
        };
        if !cap_entry.is_fresh(hlc_ts, now) || past_group_max_age(filter, hlc_ts, cap_entry.refresh_interval_ms, now) { continue; }
        if filter.matches(&cap_entry.capability) && read.admits(&contributor, &cap_entry.capability) {
            providers.insert(contributor);
        }
    }

    let demanding_nodes: Vec<NodeId> = demanding.into_iter().collect();
    let providers_vec:   Vec<NodeId> = providers.into_iter().collect();
    let demand_pressure = demanding_nodes.len() as f32 / providers_vec.len().max(1) as f32;
    DemandStatus {
        filter:          filter.clone(),
        demanding_nodes,
        providers:       providers_vec,
        demand_pressure,
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::capability::CapValue;
    use crate::framing::make_gossip_update;
    use crate::hlc::Hlc;
    use crate::store::{apply_and_notify, KvState};
    use bytes::Bytes;
    use std::sync::Arc;

    fn nid(port: u16) -> NodeId {
        NodeId::new("127.0.0.1", port).expect("valid loopback NodeId")
    }

    fn write(kv: &KvState, sender: &NodeId, key: &str, value: Bytes) {
        let hlc = Hlc::new();
        let upd = make_gossip_update(sender, 5, Arc::from(key), value, false, &hlc);
        apply_and_notify(kv, &upd);
    }

    #[test]
    fn demand_snapshot_counts_unique_demand_and_providers() {
        let ctx = crate::agent::bare_task_ctx_for_tests();
        let kv = &ctx.kv_state;
        let sender = nid(99);
        let filter = CapFilter::new("compute", "gpu");
        write(kv, &sender, "req/127.0.0.1:1/compute/gpu", filter.encode());
        write(kv, &sender, "req/127.0.0.1:2/compute/gpu", filter.encode());
        let cap = Capability::new("compute", "gpu");
        write(kv, &sender, "cap/127.0.0.1:3/compute/gpu", cap.encode());
        write(kv, &sender, "gcap/gpu-pool/compute/gpu/127.0.0.1:4", cap.encode());
        let status = demand_snapshot(&ctx, &filter, Door::Caller);
        assert_eq!(status.demanding_nodes.len(), 2);
        assert_eq!(status.providers.len(), 2);
        assert!((status.demand_pressure - 1.0).abs() < f32::EPSILON);
        // Touch CapValue so its import is meaningful when the test compiles.
        let _ = CapValue::Integer(1);
    }

    #[test]
    fn demand_snapshot_zero_providers_yields_pressure_equal_to_demand() {
        let ctx = crate::agent::bare_task_ctx_for_tests();
        let kv = &ctx.kv_state;
        let sender = nid(99);
        let filter = CapFilter::new("ai", "agent");
        write(kv, &sender, "req/127.0.0.1:1/ai/agent", filter.encode());
        write(kv, &sender, "req/127.0.0.1:2/ai/agent", filter.encode());
        write(kv, &sender, "req/127.0.0.1:3/ai/agent", filter.encode());
        let status = demand_snapshot(&ctx, &filter, Door::Caller);
        assert_eq!(status.demanding_nodes.len(), 3);
        assert_eq!(status.providers.len(), 0);
        assert!((status.demand_pressure - 3.0).abs() < f32::EPSILON);
    }

    #[test]
    fn demand_snapshot_dedupes_provider_appearing_in_cap_and_gcap() {
        let ctx = crate::agent::bare_task_ctx_for_tests();
        let kv = &ctx.kv_state;
        let sender = nid(99);
        let filter = CapFilter::new("compute", "gpu");
        let cap = Capability::new("compute", "gpu");
        write(kv, &sender, "cap/127.0.0.1:7/compute/gpu", cap.encode());
        write(kv, &sender, "gcap/gpu-pool/compute/gpu/127.0.0.1:7", cap.encode());
        let status = demand_snapshot(&ctx, &filter, Door::Caller);
        assert_eq!(status.providers.len(), 1, "should dedupe by NodeId");
    }
}
