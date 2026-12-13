//! Inter-group wiring + locality-aware resolution + capability ranking
//! (Phases 4, 5, and 6 of the locality/topology/capabilities plan).
//!
//! Two pull entry points (`resolve_wiring`, `resolve_with_locality`,
//! `resolve_wiring_with_locality`) and one push entry point
//! (`watch_wiring`) plus two send variants (`signal_wired_via`,
//! `signal_wired_via_locality`). All of them ultimately go through
//! [`wiring_snapshot`], which is the single point that walks `cap/`
//! and `gcap/`, applies the filter and ranking, and emits a
//! [`WiringStatus`].

use crate::capability::{
    CapEntry, Capability, CapFilter, CapRanking, CapValue, RankingOrder,
    WiredEmitOutcome, WiringProvider, WiringStatus, partial_cmp_cap,
};
use crate::locality::{LocalityPath, LocalityPreference};
use crate::node_id::NodeId;
use ahash::AHashMap;
use bytes::Bytes;
use std::sync::Arc;
use tracing::warn;

use super::TaskCtx;
use super::helpers::emit_signal;
use super::capability_ops::{
    AuthzRead, Door, is_cap_locality_key, now_ms, parse_cap_key_or_warn, past_group_max_age, past_max_age, scan_prefix_kv_with_ts,
};

/// Free-function variant of `dispatch_to_providers` for callers that hold
/// only `Arc<TaskCtx>` (e.g. `CapabilitiesHandle`).
pub(super) fn dispatch_to_providers_ctx(
    ctx:       &TaskCtx,
    kind:      Arc<str>,
    payload:   Bytes,
    providers: Vec<WiringProvider>,
) -> Vec<WiringProvider> {
    let mut emitted = Vec::with_capacity(providers.len());
    for provider in providers {
        let scope = match &provider {
            WiringProvider::Group { name, .. }    => crate::signal::SignalScope::Group(Arc::clone(name)),
            WiringProvider::Node  { node_id, .. } => crate::signal::SignalScope::Individual(node_id.clone()),
        };
        let _ = emit_signal(ctx, Arc::clone(&kind), scope, payload.clone());
        emitted.push(provider);
    }
    emitted
}

/// Free-function variant of [`GossipAgent::signal_wired_via`] for callers
/// that hold only `Arc<TaskCtx>` (e.g. `CapabilitiesHandle`).
///
/// When `pref` is `Some`, providers are annotated with locality depth and
/// filtered/sorted before dispatch (same logic as `signal_wired_via_locality`).
pub(super) fn signal_wired_via_ctx(
    ctx:     &TaskCtx,
    filter:  &CapFilter,
    kind:    Arc<str>,
    payload: Bytes,
    pref:    Option<crate::locality::LocalityPreference>,
) -> WiredEmitOutcome {
    let status = if let Some(pref) = pref {
        let self_loc = super::helpers::self_locality_ctx(ctx);
        let raw = wiring_snapshot(ctx, filter, Door::Caller);
        let providers = match raw {
            WiringStatus::Wired { providers } => providers,
            WiringStatus::Unwired { filter }  => return WiredEmitOutcome::Unwired { filter },
        };
        let mut annotated: Vec<WiringProvider> = providers.into_iter()
            .map(|p| annotate_provider_with_locality(p, &ctx.kv_state, self_loc.as_ref()))
            .collect();
        apply_locality_pref(&mut annotated, pref, provider_depth);
        if annotated.is_empty() {
            WiringStatus::Unwired { filter: filter.clone() }
        } else {
            WiringStatus::Wired { providers: annotated }
        }
    } else {
        wiring_snapshot(ctx, filter, Door::Caller)
    };
    let providers = match status {
        WiringStatus::Wired { providers } => providers,
        WiringStatus::Unwired { filter }  => return WiredEmitOutcome::Unwired { filter },
    };
    let emitted = dispatch_to_providers_ctx(ctx, kind, payload, providers);
    WiredEmitOutcome::Emitted { providers: emitted }
}

// ── Free helpers ─────────────────────────────────────────────────────────────

/// Computes the current [`WiringStatus`] for `filter` by scanning both
/// `cap/` (standalone providers) and `gcap/` (group projections), each entry
/// fresh and inside the filter's `max_age` as `resolve` reads it (ER35, R10-04), and each
/// advertiser admitted by the capability-authorization gate (`AuthzRead`; ER35 PR B). The
/// `shared_locality_depth` field is left as `0` here; locality is layered
/// on by `resolve_wiring_with_locality`.
///
/// When `filter.ranking` is set, providers are sorted by the named attribute
/// — Nodes by their own attribute value, Groups by the **best**-ranking
/// contributor's value (largest for `Descending`, smallest for `Ascending`).
/// Missing or incomparable values sort to the end deterministically.
pub(super) fn wiring_snapshot(
    ctx:    &TaskCtx,
    filter: &CapFilter,
    door:   Door,
) -> WiringStatus {
    let kv_state = &ctx.kv_state;
    let read = AuthzRead::new(ctx, door);
    // (provider, sort_value_if_any) tuples — we keep the sort key alongside
    // each provider so the final sort doesn't need a second lookup.
    let mut keyed: Vec<(WiringProvider, Option<CapValue>)> = Vec::new();
    let now = now_ms();

    // Standalone-node providers from cap/.
    for (key, bytes, hlc_ts) in scan_prefix_kv_with_ts(kv_state, "cap/") {
        if is_cap_locality_key(&key) { continue; }
        let Some((node_id, _ns, _name)) = parse_cap_key_or_warn("cap/", &key) else { continue };
        let Some(cap_entry) = CapEntry::decode(&bytes)
            .or_else(|| Capability::decode(&bytes).map(|cap| CapEntry { capability: cap, refresh_interval_ms: 60_000 }))
        else {
            warn!(key = %key, "malformed Capability — peer sent bytes that did not decode");
            continue;
        };
        if !cap_entry.is_fresh(hlc_ts, now) { continue; }
        if past_max_age(filter, hlc_ts, now) { continue; }
        let cap = cap_entry.capability;
        if !filter.matches(&cap) { continue; }
        if !read.admits(&node_id, &cap) { continue; }
        let sort_value = filter.ranking.as_ref()
            .and_then(|r| cap.attributes.get(&r.attribute).cloned());
        keyed.push((
            WiringProvider::Node { node_id, capability: cap, shared_locality_depth: 0 },
            sort_value,
        ));
    }

    // Group providers from gcap/. Key format: gcap/{group}/{ns}/{name}/{contributor}.
    // One matching contributor entry is enough for the group to count as a
    // provider; we collect every contributor so callers can observe partial
    // coverage if they want. The per-group best ranking value is the
    // most-ranking-favoured value across contributors.
    let mut groups: AHashMap<Arc<str>, (Vec<NodeId>, Option<CapValue>)> = AHashMap::new();
    for (key, bytes, hlc_ts) in scan_prefix_kv_with_ts(kv_state, "gcap/") {
        let Some((group, contributor)) = parse_gcap_key(&key, filter) else { continue };
        let Some(cap_entry) = CapEntry::decode(&bytes)
            .or_else(|| Capability::decode(&bytes).map(|cap| CapEntry { capability: cap, refresh_interval_ms: 60_000 }))
        else {
            warn!(key = %key, "malformed Capability — peer sent bytes that did not decode");
            continue;
        };
        if !cap_entry.is_fresh(hlc_ts, now) { continue; }
        if past_group_max_age(filter, hlc_ts, cap_entry.refresh_interval_ms, now) { continue; }
        let cap = cap_entry.capability;
        if !filter.matches(&cap) { continue; }
        // A group's contributor is an advertiser of `ns/name` too: the gate is per contributor (ER35 PR B).
        if !read.admits(&contributor, &cap) { continue; }
        let candidate = filter.ranking.as_ref()
            .and_then(|r| cap.attributes.get(&r.attribute).cloned());
        let entry = groups.entry(group).or_default();
        entry.0.push(contributor);
        if let Some(ranking) = &filter.ranking {
            entry.1 = better_value(entry.1.take(), candidate, ranking.order);
        }
    }
    for (name, (contributors, sort_value)) in groups {
        keyed.push((
            WiringProvider::Group { name, contributors, shared_locality_depth: 0 },
            sort_value,
        ));
    }

    if let Some(ranking) = &filter.ranking {
        keyed.sort_by(|a, b| cmp_optional_capvalues(&a.1, &b.1, ranking.order));
    }

    let providers: Vec<WiringProvider> = keyed.into_iter().map(|(p, _)| p).collect();
    if providers.is_empty() {
        WiringStatus::Unwired { filter: filter.clone() }
    } else {
        WiringStatus::Wired { providers }
    }
}

/// Ranks `(NodeId, Capability)` matches from `resolve()` by `ranking.attribute`.
/// Stable sort by [`cmp_optional_capvalues`]; entries missing the ranked attribute land at the end.
pub(super) fn rank_node_matches(matches: &mut [(NodeId, Capability)], ranking: &CapRanking) {
    matches.sort_by(|a, b| {
        let av = a.1.attributes.get(&ranking.attribute);
        let bv = b.1.attributes.get(&ranking.attribute);
        cmp_optional_capvalues(&av.cloned(), &bv.cloned(), ranking.order)
    });
}

/// Picks the more-favoured `CapValue` under `order`. Used to track each group's
/// best ranking value as we scan `gcap/` contributors — by the same order as the
/// final sort ([`cmp_optional_capvalues`]), so a NaN contributor does not hold the
/// group's place ahead of a real value.
fn better_value(current: Option<CapValue>, candidate: Option<CapValue>, order: RankingOrder) -> Option<CapValue> {
    match (current, candidate) {
        (None, c)            => c,
        (Some(prev), None)   => Some(prev),
        (Some(prev), Some(c)) => {
            let prefer_new = rank_cmp(&c, &prev, order) == std::cmp::Ordering::Less;
            Some(if prefer_new { c } else { prev })
        }
    }
}

/// Where a value sits in a ranking's fixed type order (ER14, R10-11): numbers — an
/// `Integer` and a `Float` compare by value — then versions, text and booleans, then
/// a `Float(NaN)`. A ranking over one type never sees this order; it makes a mixed
/// set a total order instead of a scan-order accident.
fn rank_class(v: &CapValue) -> u8 {
    match v {
        CapValue::Integer(_)                  => 0,
        CapValue::Float(f) if !f.is_nan()     => 0,
        CapValue::Version(_)                  => 1,
        CapValue::Text(_)                     => 2,
        CapValue::Bool(_)                     => 3,
        CapValue::Float(_)                    => 4, // NaN: incomparable, after every comparable value
    }
}

/// An `i64` against a non-NaN `f64`, exactly — not through a cast, which rounds above 2^53.
fn cmp_int_float(i: i64, f: f64) -> std::cmp::Ordering {
    use std::cmp::Ordering;
    const TWO_63: f64 = 9_223_372_036_854_775_808.0;
    if f >= TWO_63 { return Ordering::Less; }
    if f < -TWO_63 { return Ordering::Greater; }
    let whole = f.trunc();
    // `whole` is in [-2^63, 2^63) and integral, so the cast is exact; the fraction is exact too.
    match i.cmp(&(whole as i64)) {
        Ordering::Equal => 0.0f64.partial_cmp(&(f - whole)).unwrap_or(Ordering::Equal),
        o => o,
    }
}

/// Two values of one [`rank_class`], ascending. Total within a class: NaN never reaches the
/// `Float` arm's comparison (its class is its own, and two NaNs tie).
fn cmp_within_class(a: &CapValue, b: &CapValue) -> std::cmp::Ordering {
    use std::cmp::Ordering;
    match (a, b) {
        (CapValue::Integer(x), CapValue::Integer(y)) => x.cmp(y),
        (CapValue::Float(x),   CapValue::Float(y))   => x.partial_cmp(y).unwrap_or(Ordering::Equal),
        (CapValue::Integer(i), CapValue::Float(f))   => cmp_int_float(*i, *f),
        (CapValue::Float(f),   CapValue::Integer(i)) => cmp_int_float(*i, *f).reverse(),
        _ => partial_cmp_cap(a, b).unwrap_or(Ordering::Equal),
    }
}

/// Two present values under `order`: the type order first, which `order` does not
/// reverse, then the values in the requested direction.
fn rank_cmp(a: &CapValue, b: &CapValue, order: RankingOrder) -> std::cmp::Ordering {
    let (ca, cb) = (rank_class(a), rank_class(b));
    if ca != cb {
        return ca.cmp(&cb);
    }
    let raw = cmp_within_class(a, b);
    match order {
        RankingOrder::Ascending  => raw,
        RankingOrder::Descending => raw.reverse(),
    }
}

/// Compares two optional `CapValue`s under `order` — a total order, which `sort_by`
/// needs (ER14, R10-11). Present values rank by [`rank_cmp`]: numbers by value (an
/// `Integer` beside a `Float` included), then versions, text and booleans, each in
/// the requested direction; a `Float(NaN)` after every comparable value; a missing
/// attribute last. Ties — two NaNs, two missing, equal values — keep scan order
/// under the stable sort. Until ER14 an incomparable pair was `Equal`, which is not
/// transitive: a NaN or an integer beside a float could leave measured providers
/// out of order, and a NaN first.
fn cmp_optional_capvalues(
    a:     &Option<CapValue>,
    b:     &Option<CapValue>,
    order: RankingOrder,
) -> std::cmp::Ordering {
    use std::cmp::Ordering;
    match (a, b) {
        (Some(av), Some(bv)) => rank_cmp(av, bv, order),
        (Some(_), None) => Ordering::Less,
        (None, Some(_)) => Ordering::Greater,
        (None, None)    => Ordering::Equal,
    }
}

/// Looks up `peer_localities[node]` and returns `shared_prefix_len` against
/// `self_loc`. Returns `0` when either side has no known locality — that's
/// the correct "no known sharing" answer and matches the semantics of
/// `LocalityPath::shared_prefix_len` when one path is empty.
pub(super) fn locality_depth(
    kv_state: &crate::store::KvState,
    self_loc: Option<&LocalityPath>,
    node:     &NodeId,
) -> usize {
    let Some(self_loc) = self_loc else { return 0; };
    let guard = kv_state.peer_localities.pin();
    match guard.get(node) {
        Some(other) => self_loc.shared_prefix_len(other),
        None        => 0,
    }
}

/// Replaces a provider's `shared_locality_depth` with the value computed
/// against our own locality. For groups, the value is the **maximum** across
/// the listed contributors.
pub(super) fn annotate_provider_with_locality(
    provider: WiringProvider,
    kv_state: &crate::store::KvState,
    self_loc: Option<&LocalityPath>,
) -> WiringProvider {
    match provider {
        WiringProvider::Node { node_id, capability, .. } => {
            let depth = locality_depth(kv_state, self_loc, &node_id);
            WiringProvider::Node { node_id, capability, shared_locality_depth: depth }
        }
        WiringProvider::Group { name, contributors, .. } => {
            let depth = contributors.iter()
                .map(|n| locality_depth(kv_state, self_loc, n))
                .max()
                .unwrap_or(0);
            WiringProvider::Group { name, contributors, shared_locality_depth: depth }
        }
    }
}

#[inline]
pub(super) fn provider_depth(p: &WiringProvider) -> usize {
    match p {
        WiringProvider::Node  { shared_locality_depth, .. } => *shared_locality_depth,
        WiringProvider::Group { shared_locality_depth, .. } => *shared_locality_depth,
    }
}

/// Applies a [`LocalityPreference`] to an annotated provider list in place.
/// `depth_of` extracts the integer depth from each element. Stable sort so
/// providers of equal depth retain their original ordering (scan order).
pub(super) fn apply_locality_pref<T, F>(items: &mut Vec<T>, pref: LocalityPreference, depth_of: F)
where
    F: Fn(&T) -> usize,
{
    match pref {
        LocalityPreference::Any => {}
        LocalityPreference::PreferShared(_) => {
            items.sort_by_key(|item| std::cmp::Reverse(depth_of(item)));
        }
        LocalityPreference::Strict(threshold) => {
            items.retain(|item| depth_of(item) >= threshold);
            items.sort_by_key(|item| std::cmp::Reverse(depth_of(item)));
        }
    }
}

// ── gcap/ key parsing ────────────────────────────────────────────────────────

/// Parsed shape of a `gcap/{group}/{ns}/{name}/{contributor}` key.
struct GcapKeyShape {
    group:       Arc<str>,
    namespace:   Arc<str>,
    name:        Arc<str>,
    contributor: NodeId,
}

/// Parses the shape of a `gcap/` key. Returns `None` only when the key is
/// genuinely malformed (wrong segment count, contributor not a `NodeId`, etc.).
/// Filter matching is a separate concern handled by the caller.
fn parse_gcap_key_shape(key: &str) -> Option<GcapKeyShape> {
    let rest = key.strip_prefix("gcap/")?;
    let mut parts = rest.splitn(4, '/');
    let group       = parts.next()?;
    let namespace   = parts.next()?;
    let name        = parts.next()?;
    let contributor = parts.next()?;
    if contributor.contains('/') { return None; }
    let contributor = contributor.parse::<NodeId>().ok()?;
    Some(GcapKeyShape {
        group:       Arc::from(group),
        namespace:   Arc::from(namespace),
        name:        Arc::from(name),
        contributor,
    })
}

/// Splits `gcap/{group}/{ns}/{name}/{contributor}` into `(group, contributor)`
/// when `(ns, name)` match the filter's `(namespace, name)`. Returns `None`
/// for misshapen keys (logged as warn) or non-matching namespace/name pairs
/// (silent — that's normal flow).
pub(super) fn parse_gcap_key(key: &str, filter: &CapFilter) -> Option<(Arc<str>, NodeId)> {
    let shape = match parse_gcap_key_shape(key) {
        Some(s) => s,
        None => {
            warn!(key = %key, "malformed gcap/ key — could not parse shape");
            return None;
        }
    };
    if shape.namespace != filter.namespace || shape.name != filter.name {
        return None;
    }
    Some((shape.group, shape.contributor))
}

#[cfg(test)]
mod tests {
    use super::*;

    fn nid(port: u16) -> NodeId {
        NodeId::new("127.0.0.1", port).expect("valid loopback NodeId")
    }

    #[test]
    fn parse_gcap_key_extracts_group_and_contributor() {
        let filter = CapFilter::new("compute", "gpu");
        let key = "gcap/gpu-workers/compute/gpu/127.0.0.1:8080";
        let (group, contributor) = parse_gcap_key(key, &filter).expect("parse");
        assert_eq!(group.as_ref(), "gpu-workers");
        assert_eq!(contributor.to_string(), "127.0.0.1:8080");
    }

    #[test]
    fn parse_gcap_key_rejects_wrong_namespace_or_name() {
        let key = "gcap/gpu-workers/compute/gpu/127.0.0.1:8080";
        let wrong_ns   = CapFilter::new("storage", "gpu");
        let wrong_name = CapFilter::new("compute", "tpu");
        assert!(parse_gcap_key(key, &wrong_ns).is_none());
        assert!(parse_gcap_key(key, &wrong_name).is_none());
    }

    #[test]
    fn parse_gcap_key_rejects_truncated() {
        let filter = CapFilter::new("compute", "gpu");
        assert!(parse_gcap_key("gcap/gpu-workers/compute/gpu", &filter).is_none());
        assert!(parse_gcap_key("gcap/gpu-workers/compute", &filter).is_none());
    }

    #[test]
    fn apply_locality_pref_any_preserves_order() {
        let mut v = vec![5usize, 1, 3, 0];
        apply_locality_pref(&mut v, LocalityPreference::Any, |x| *x);
        assert_eq!(v, vec![5, 1, 3, 0]);
    }

    #[test]
    fn apply_locality_pref_prefer_shared_sorts_descending() {
        let mut v = vec![0usize, 3, 1, 2];
        apply_locality_pref(&mut v, LocalityPreference::PreferShared(0), |x| *x);
        assert_eq!(v, vec![3, 2, 1, 0]);
    }

    #[test]
    fn apply_locality_pref_strict_filters_and_sorts() {
        let mut v = vec![0usize, 3, 1, 2];
        apply_locality_pref(&mut v, LocalityPreference::Strict(2), |x| *x);
        assert_eq!(v, vec![3, 2]);
    }

    #[test]
    fn apply_locality_pref_strict_can_empty() {
        let mut v = vec![0usize, 1];
        apply_locality_pref(&mut v, LocalityPreference::Strict(5), |x| *x);
        assert!(v.is_empty());
    }

    #[test]
    fn rank_node_matches_sorts_descending() {
        let mut matches = vec![
            (nid(1), Capability::new("compute", "gpu").with("vram_gb", CapValue::Integer(24))),
            (nid(2), Capability::new("compute", "gpu").with("vram_gb", CapValue::Integer(80))),
            (nid(3), Capability::new("compute", "gpu").with("vram_gb", CapValue::Integer(48))),
        ];
        let ranking = CapRanking {
            attribute: Arc::from("vram_gb"),
            order:     RankingOrder::Descending,
        };
        rank_node_matches(&mut matches, &ranking);
        let order: Vec<u16> = matches.iter()
            .map(|(n, _)| n.to_string().split(':').nth(1).unwrap().parse().unwrap())
            .collect();
        assert_eq!(order, vec![2, 3, 1]);
    }

    #[test]
    fn rank_node_matches_missing_attribute_sorts_last() {
        let mut matches = vec![
            (nid(1), Capability::new("ai", "agent")),
            (nid(2), Capability::new("ai", "agent").with("model_size", CapValue::Integer(70))),
            (nid(3), Capability::new("ai", "agent")),
        ];
        let ranking = CapRanking {
            attribute: Arc::from("model_size"),
            order:     RankingOrder::Descending,
        };
        rank_node_matches(&mut matches, &ranking);
        let first_port: u16 = matches[0].0.to_string().split(':').nth(1).unwrap().parse().unwrap();
        assert_eq!(first_port, 2);
    }

    #[test]
    fn better_value_prefers_larger_for_descending() {
        let result = better_value(
            Some(CapValue::Integer(5)),
            Some(CapValue::Integer(10)),
            RankingOrder::Descending,
        );
        assert_eq!(result, Some(CapValue::Integer(10)));
    }

    #[test]
    fn better_value_prefers_smaller_for_ascending() {
        let result = better_value(
            Some(CapValue::Integer(5)),
            Some(CapValue::Integer(10)),
            RankingOrder::Ascending,
        );
        assert_eq!(result, Some(CapValue::Integer(5)));
    }

    #[test]
    fn better_value_handles_missing_inputs() {
        assert_eq!(
            better_value(None, Some(CapValue::Integer(3)), RankingOrder::Descending),
            Some(CapValue::Integer(3)),
        );
        assert_eq!(
            better_value(Some(CapValue::Integer(7)), None, RankingOrder::Descending),
            Some(CapValue::Integer(7)),
        );
        assert_eq!(
            better_value(None, None, RankingOrder::Ascending),
            None,
        );
    }

    // ── ER14: the ranking comparator is a total order ─────────────────────

    fn port_of(n: &NodeId) -> u16 {
        n.to_string().split(':').nth(1).unwrap().parse().unwrap()
    }

    fn ranked(values: &[(u16, Option<CapValue>)], order: RankingOrder) -> Vec<u16> {
        let mut matches: Vec<(NodeId, Capability)> = values.iter().map(|(p, v)| {
            let cap = Capability::new("net", "relay");
            (nid(*p), match v { Some(v) => cap.with("latency", v.clone()), None => cap })
        }).collect();
        rank_node_matches(&mut matches, &CapRanking { attribute: Arc::from("latency"), order });
        matches.iter().map(|(n, _)| port_of(n)).collect()
    }

    #[test]
    fn an_integer_and_a_float_rank_by_value() {
        // R10-11: `latency = 7` beside `latency = 7.5` were incomparable, so the sort kept scan order.
        let v = [(1, Some(CapValue::Integer(7))), (2, Some(CapValue::Float(7.5))), (3, Some(CapValue::Integer(5)))];
        assert_eq!(ranked(&v, RankingOrder::Ascending), vec![3, 1, 2]);
        assert_eq!(ranked(&v, RankingOrder::Descending), vec![2, 1, 3]);
        // Exact, not through an f64 cast: 2^53 + 1 is above the float 2^53.
        let big = [(1, Some(CapValue::Integer((1i64 << 53) + 1))), (2, Some(CapValue::Float((1u64 << 53) as f64)))];
        assert_eq!(ranked(&big, RankingOrder::Ascending), vec![2, 1]);
    }

    #[test]
    fn a_nan_sorts_after_every_comparable_value_in_either_order() {
        // The type's doc: an incomparable value sorts to the end, deterministically.
        let v = [(1, Some(CapValue::Float(f64::NAN))), (2, Some(CapValue::Float(3.0))), (3, Some(CapValue::Float(1.0))), (4, None)];
        assert_eq!(ranked(&v, RankingOrder::Ascending), vec![3, 2, 1, 4]);
        assert_eq!(ranked(&v, RankingOrder::Descending), vec![2, 3, 1, 4]);
    }

    #[test]
    fn mixed_types_rank_by_a_fixed_type_order_and_missing_is_last() {
        let v = [
            (1, Some(CapValue::Text(Arc::from("fast")))),
            (2, None),
            (3, Some(CapValue::Bool(true))),
            (4, Some(CapValue::Integer(9))),
            (5, Some(CapValue::Version([1, 0, 0]))),
            (6, Some(CapValue::Float(f64::NAN))),
            (7, Some(CapValue::Float(2.5))),
        ];
        // Numbers, then versions, then text, then booleans; NaN after them; missing last.
        assert_eq!(ranked(&v, RankingOrder::Ascending), vec![7, 4, 5, 1, 3, 6, 2]);
        assert_eq!(ranked(&v, RankingOrder::Descending), vec![4, 7, 5, 1, 3, 6, 2]);
    }

    #[test]
    fn the_ranking_comparator_is_a_total_order_on_a_wide_mix() {
        // Every triple is transitive and every pair antisymmetric: what `sort_by` needs.
        let vals: Vec<Option<CapValue>> = vec![
            None,
            Some(CapValue::Float(f64::NAN)),
            Some(CapValue::Float(-0.0)),
            Some(CapValue::Integer(0)),
            Some(CapValue::Float(0.5)),
            Some(CapValue::Integer(1)),
            Some(CapValue::Float(f64::INFINITY)),
            Some(CapValue::Float(f64::NEG_INFINITY)),
            Some(CapValue::Integer(i64::MAX)),
            Some(CapValue::Integer(i64::MIN)),
            Some(CapValue::Float(9.3e18)),
            Some(CapValue::Text(Arc::from("a"))),
            Some(CapValue::Bool(false)),
            Some(CapValue::Version([0, 1, 0])),
        ];
        for order in [RankingOrder::Ascending, RankingOrder::Descending] {
            for a in &vals {
                for b in &vals {
                    let ab = cmp_optional_capvalues(a, b, order);
                    assert_eq!(ab, cmp_optional_capvalues(b, a, order).reverse(), "{a:?} vs {b:?}");
                    for c in &vals {
                        let bc = cmp_optional_capvalues(b, c, order);
                        if ab != std::cmp::Ordering::Greater && bc != std::cmp::Ordering::Greater {
                            assert_ne!(cmp_optional_capvalues(a, c, order), std::cmp::Ordering::Greater,
                                "{a:?} <= {b:?} <= {c:?} but {a:?} > {c:?} ({order:?})");
                        }
                    }
                }
            }
        }
    }

    #[test]
    fn a_large_mixed_ranking_comes_back_sorted() {
        // §7 asked whether `sort_by` can panic on the old comparator: past the small-sort threshold the
        // standard sort may detect an inconsistent order. Seeded, so the run is reproducible.
        let mut seed: u64 = 0x9e37_79b9_7f4a_7c15;
        let mut next = || { seed ^= seed << 13; seed ^= seed >> 7; seed ^= seed << 17; seed };
        let values: Vec<(u16, Option<CapValue>)> = (0..400u16).map(|i| {
            let r = next();
            let v = match r % 5 {
                0 => Some(CapValue::Float(f64::NAN)),
                1 => Some(CapValue::Integer((r >> 8) as i64 % 1000)),
                2 => Some(CapValue::Float(((r >> 8) % 1000) as f64 + 0.5)),
                3 => None,
                _ => Some(CapValue::Text(Arc::from(format!("t{}", (r >> 8) % 50)))),
            };
            (1000 + i, v)
        }).collect();
        let by_port: std::collections::HashMap<u16, Option<CapValue>> = values.iter().cloned().collect();
        for order in [RankingOrder::Ascending, RankingOrder::Descending] {
            let out = std::panic::catch_unwind(|| ranked(&values, order)).expect("the sort did not panic");
            for w in out.windows(2) {
                assert_ne!(cmp_optional_capvalues(&by_port[&w[0]], &by_port[&w[1]], order), std::cmp::Ordering::Greater,
                    "out of order: {:?} before {:?}", by_port[&w[0]], by_port[&w[1]]);
            }
        }
    }

    #[test]
    fn a_group_s_best_value_is_not_held_by_a_nan() {
        // The per-group best uses the same order: a NaN contributor does not mask a real value.
        assert_eq!(
            better_value(Some(CapValue::Float(f64::NAN)), Some(CapValue::Float(5.0)), RankingOrder::Ascending),
            Some(CapValue::Float(5.0)),
        );
        assert_eq!(
            better_value(Some(CapValue::Integer(7)), Some(CapValue::Float(7.5)), RankingOrder::Descending),
            Some(CapValue::Float(7.5)),
        );
    }

    #[test]
    fn the_ranking_order_holds_at_the_numeric_extremes() {
        use std::cmp::Ordering::*;
        let two53 = (1u64 << 53) as f64;
        let vals: Vec<Option<CapValue>> = vec![
            None,
            Some(CapValue::Float(f64::NAN)), Some(CapValue::Float(-f64::NAN)),
            Some(CapValue::Float(0.0)), Some(CapValue::Float(-0.0)), Some(CapValue::Integer(0)),
            Some(CapValue::Float(f64::MIN_POSITIVE)), Some(CapValue::Float(-f64::MIN_POSITIVE)), Some(CapValue::Float(5e-324)),
            Some(CapValue::Integer(1i64 << 53)), Some(CapValue::Integer((1i64 << 53) + 1)), Some(CapValue::Integer((1i64 << 53) - 1)),
            Some(CapValue::Float(two53)), Some(CapValue::Float(two53 + 2.0)), Some(CapValue::Float(two53 - 1.0)),
            Some(CapValue::Integer(i64::MAX)), Some(CapValue::Integer(i64::MAX - 1)), Some(CapValue::Integer(i64::MIN)), Some(CapValue::Integer(i64::MIN + 1)),
            Some(CapValue::Float(9_223_372_036_854_775_808.0)), Some(CapValue::Float(-9_223_372_036_854_775_808.0)),
            Some(CapValue::Float(9_223_372_036_854_774_784.0)), Some(CapValue::Float(-9_223_372_036_854_777_856.0)),
            Some(CapValue::Float(f64::INFINITY)), Some(CapValue::Float(f64::NEG_INFINITY)), Some(CapValue::Float(f64::MAX)), Some(CapValue::Float(f64::MIN)),
            Some(CapValue::Float(-1.5)), Some(CapValue::Integer(-1)), Some(CapValue::Integer(-2)), Some(CapValue::Float(-1.0)),
            Some(CapValue::Text(Arc::from(""))), Some(CapValue::Text(Arc::from("b"))),
            Some(CapValue::Bool(true)), Some(CapValue::Bool(false)),
            Some(CapValue::Version([0, 0, 0])), Some(CapValue::Version([u32::MAX as _, 0, 0])),
        ];
        for order in [RankingOrder::Ascending, RankingOrder::Descending] {
            for a in &vals { for b in &vals {
                let ab = cmp_optional_capvalues(a, b, order);
                assert_eq!(ab, cmp_optional_capvalues(b, a, order).reverse(), "antisym {a:?} {b:?}");
                for c in &vals {
                    let bc = cmp_optional_capvalues(b, c, order);
                    let ac = cmp_optional_capvalues(a, c, order);
                    if ab == Equal && bc == Equal { assert_eq!(ac, Equal, "eq-trans {a:?} {b:?} {c:?}"); }
                    if ab == Less && bc != Greater { assert_eq!(ac, Less, "lt-trans {a:?} {b:?} {c:?} {order:?}"); }
                    if ab != Greater && bc == Less { assert_eq!(ac, Less, "lt-trans2 {a:?} {b:?} {c:?} {order:?}"); }
                }
            }}
        }
        let asc = RankingOrder::Ascending;
        let c = |a: CapValue, b: CapValue| cmp_optional_capvalues(&Some(a), &Some(b), asc);
        assert_eq!(c(CapValue::Integer(1 << 53), CapValue::Float(two53)), Equal);
        assert_eq!(c(CapValue::Integer((1 << 53) + 1), CapValue::Float(two53)), Greater);
        assert_eq!(c(CapValue::Integer((1 << 53) + 1), CapValue::Float(two53 + 2.0)), Less);
        assert_eq!(c(CapValue::Integer(i64::MAX), CapValue::Float(9_223_372_036_854_775_808.0)), Less);
        assert_eq!(c(CapValue::Integer(i64::MIN), CapValue::Float(-9_223_372_036_854_775_808.0)), Equal);
        assert_eq!(c(CapValue::Integer(i64::MIN), CapValue::Float(-9_223_372_036_854_777_856.0)), Greater);
        assert_eq!(c(CapValue::Integer(-2), CapValue::Float(-1.5)), Less);
        assert_eq!(c(CapValue::Integer(-1), CapValue::Float(-1.5)), Greater);
        assert_eq!(c(CapValue::Integer(0), CapValue::Float(-0.0)), Equal);
        assert_eq!(c(CapValue::Integer(0), CapValue::Float(5e-324)), Less);
        assert_eq!(c(CapValue::Integer(0), CapValue::Float(-5e-324)), Greater);
    }

    // ── suggest_leader ────────────────────────────────────────────────────

    #[cfg(feature = "consensus")]
    fn make_agent_for_suggest() -> crate::GossipAgent {
        crate::GossipAgent::new(nid(0), crate::GossipConfig::default())
    }

    #[test]
    #[cfg(feature = "consensus")]
    fn suggest_leader_weighs_trust_over_load() {
        use crate::signal::{encode_load_state, LoadState};
        use crate::consensus_ns;

        let agent = make_agent_for_suggest();
        let now_ms = std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH).unwrap().as_millis() as u64;

        let node_b = nid(7011);
        let node_c = nid(7012);
        let _ = agent.kv().set(format!("grp/workers/{}", node_b), bytes::Bytes::from_static(b"1"));
        let _ = agent.kv().set(format!("grp/workers/{}", node_c), bytes::Bytes::from_static(b"1"));

        let b_state = LoadState { fill_ratio: 0.8, is_opaque: false, written_at_ms: now_ms };
        let c_state = LoadState { fill_ratio: 0.2, is_opaque: false, written_at_ms: now_ms };
        let _ = agent.kv().set(format!("sys/load/{}/task", node_b), encode_load_state(&b_state));
        let _ = agent.kv().set(format!("sys/load/{}/task", node_c), encode_load_state(&c_state));

        let trusted_b = vec![node_b.clone()];
        for port in [7020u16, 7021, 7022, 7023] {
            let voter = nid(port);
            let encoded = mycelium_core::serde_fixint::to_vec(&trusted_b).unwrap();
            let _ = agent.kv().set(format!("{}{}/{}", consensus_ns::TRUST, "workers", voter), encoded);
        }

        let suggested = agent.consensus().suggest_leader("workers", "task", std::time::Duration::from_secs(600));
        assert_eq!(suggested, node_b, "B should be preferred despite higher load because it has higher trust");
    }

    #[test]
    #[cfg(feature = "consensus")]
    fn suggest_leader_returns_least_loaded_member() {
        use crate::signal::{encode_load_state, LoadState};

        let agent = make_agent_for_suggest();
        let now_ms = std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH).unwrap().as_millis() as u64;

        let node_a = nid(7001);
        let node_b = nid(7002);
        let _ = agent.kv().set(format!("grp/workers/{}", node_a), bytes::Bytes::from_static(b"1"));
        let _ = agent.kv().set(format!("grp/workers/{}", node_b), bytes::Bytes::from_static(b"1"));

        let heavy = LoadState { fill_ratio: 0.9, is_opaque: true,  written_at_ms: now_ms };
        let light = LoadState { fill_ratio: 0.1, is_opaque: false, written_at_ms: now_ms };
        let _ = agent.kv().set(format!("sys/load/{}/task", node_a), encode_load_state(&heavy));
        let _ = agent.kv().set(format!("sys/load/{}/task", node_b), encode_load_state(&light));

        let suggested = agent.consensus().suggest_leader("workers", "task", std::time::Duration::from_secs(600));
        assert_eq!(suggested, node_b, "suggest_leader should pick the lighter-loaded member");
    }
}
