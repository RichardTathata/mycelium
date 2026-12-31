//! **The standing records this node counts**: members removed, and who may provide a capability
//! ([`mycelium_core::tls::standing`]).
//!
//! **One counts when a key on this node's list signed it** (`GossipConfig::membership_authorities`, `capability_authorities`).
//! What is counted is kept in memory and in the identity journal, so nothing a member writes in the shared store takes it back:
//! a record deleted there, or an older one put in its place, is written again by the next member that notices. Two ways round
//! remain: a node that joins while the record is gone from the store does not learn of it, and neither does one that lost its
//! journal.
//!
//! **A policy that cannot be verified closes its capability**, where no verified one is known: nobody qualifies. A member can so
//! block a capability, which is counted and logged, and can never open one. A node that lists no authority for policies ignores
//! them all, or any member could close every capability of a fleet that never used them.
//!
//! The list is read at the start and this node's fleet never changes, so what was found of a value stands for as long as the value
//! is the same. Each is checked once.

use super::TaskCtx;
use crate::node_id::NodeId;
use crate::signal::kv_ns::MEMBERSHIP_REMOVED;
use bytes::Bytes;
use mycelium_core::error::GossipError;
use mycelium_core::sig::KeyId;
use mycelium_core::tls::sha256;
use mycelium_core::tls::standing::{parse_authority, StandingRecord, StandingRefused, Statement, CAPABILITY_POLICY_PREFIX};
use std::collections::HashSet;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, OnceLock};

type Writers = Arc<papaya::HashMap<NodeId, mycelium_core::writer::WriterEntry>>;

/// Values checked for the first time in one pass over the store. When more wait, another pass follows.
const FRESH_PER_PASS: usize = 64;

#[derive(Clone)]
struct Held {
    record: StandingRecord,
    bytes: Bytes,
    /// Whether the journal holds it.
    durable: Arc<AtomicBool>,
}

/// The keys this node lists, read once.
#[derive(Default)]
struct Lists {
    membership: Vec<KeyId>,
    capability: Vec<KeyId>,
}

#[derive(Default)]
pub(crate) struct Standing {
    lists: OnceLock<Lists>,
    /// What stands for each path of the store: the latest removal of a node, and the latest policy for a capability.
    held: papaya::HashMap<String, Held>,
    /// The values that do not count, by path, with their hash.
    refused: papaya::HashMap<String, [u8; 32]>,
    /// What the journal held at the start, not checked yet.
    journaled: papaya::HashSet<Vec<u8>>,
    writers: OnceLock<Writers>,
    /// Test only: the fleet of a context without an identity.
    #[cfg(test)]
    fleet_for_test: OnceLock<mycelium_core::sig::FleetId>,
    /// Test only: signatures checked.
    #[cfg(test)]
    pub(crate) checked: std::sync::atomic::AtomicU64,
}

impl Standing {
    /// Take a record from the journal, to be checked by [`start`].
    pub(crate) fn restore(&self, bytes: Vec<u8>) {
        self.journaled.pin().insert(bytes);
    }

    /// A context with no configuration and no identity: what it lists, and its fleet.
    #[cfg(all(test, feature = "compliance"))]
    pub(crate) fn lists_for_test(&self, fleet: mycelium_core::sig::FleetId, membership: &[KeyId], capability: &[KeyId]) {
        assert!(self.fleet_for_test.set(fleet).is_ok() && self.lists.set(Lists { membership: membership.to_vec(), capability: capability.to_vec() }).is_ok());
    }

    #[cfg(test)]
    pub(crate) fn all_on_disk_for_test(&self) -> bool {
        self.held.pin().values().all(|h| h.durable.load(Ordering::Acquire))
    }
}

/// How far ahead of this node's clock a policy handed to it may be dated: as a client's certificate.
fn skew_ms(ctx: &TaskCtx) -> u64 {
    match ctx.config.max_clock_drift_ms {
        0 => 300_000,
        d => d,
    }
}

fn ledger(ctx: &TaskCtx) -> &Standing {
    &ctx.identity_ledger.standing
}

fn lists(ctx: &TaskCtx) -> &Lists {
    let read = |list: &[String]| list.iter().filter_map(|a| parse_authority(a).ok()).collect();
    ledger(ctx).lists.get_or_init(|| Lists { membership: read(&ctx.config.membership_authorities), capability: read(&ctx.config.capability_authorities) })
}

/// Read `bytes`, which lies at `path` where a path is given, and check who signed it.
fn check(ctx: &TaskCtx, path: Option<&str>, bytes: &[u8]) -> Result<StandingRecord, StandingRefused> {
    let record = StandingRecord::decode(bytes)?;
    if path.is_some_and(|p| p != record.statement.path()) {
        return Err(StandingRefused::Malformed("it lies at another place than its own"));
    }
    check_signed(ctx, &record).map(|()| record)
}

fn check_signed(ctx: &TaskCtx, record: &StandingRecord) -> Result<(), StandingRefused> {
    let fleet = ctx.tls.get().map(|t| t.fleet());
    #[cfg(test)]
    let fleet = fleet.or(ledger(ctx).fleet_for_test.get().copied());
    let Some(fleet) = fleet else { return Err(StandingRefused::Malformed("this node has no identity, and so no fleet")) };
    let authorities = match &record.statement {
        Statement::Removal(_) => &lists(ctx).membership,
        Statement::Policy(_) => &lists(ctx).capability,
    };
    #[cfg(test)]
    ledger(ctx).checked.fetch_add(1, Ordering::Relaxed);
    record.check(fleet, authorities)
}

/// Of two for one path, the one made later stands; of two made at once, the same one everywhere. For a removal too, though it says
/// nothing new: said again by an authority's next key, it must not fall with the old one.
fn stands_over(new: &Held, held: &Held) -> bool {
    let rank = |h: &Held| (h.record.statement.issued_at_ms(), sha256(&h.bytes));
    rank(new) > rank(held)
}

/// Count `record`, which has been checked. `durable` when it came from the journal. Whether it stands now, or did before.
fn count(ctx: &TaskCtx, record: StandingRecord, durable: bool) -> bool {
    let bytes = Bytes::from(record.encode());
    let new = Held { record, bytes, durable: Arc::new(AtomicBool::new(durable)) };
    let (mut added, mut stands) = (false, false);
    ledger(ctx).held.pin().compute(new.record.statement.path(), |held| {
        added = held.is_none_or(|(_, held)| stands_over(&new, held));
        stands = added || held.is_some_and(|(_, held)| held.bytes == new.bytes);
        if added { papaya::Operation::Insert(new.clone()) } else { papaya::Operation::Abort(()) }
    });
    if added {
        match &new.record.statement {
            Statement::Removal(r) => remove_member(ctx, &r.node, &r.keys, &r.reason),
            Statement::Policy(p) => tracing::info!(capability = %format!("{}/{}", p.namespace, p.name), roles = ?p.required_roles, "a policy over who may provide a capability is in force"),
        }
        if !durable {
            ctx.identity_ledger.journal_standing(new.bytes.to_vec(), Arc::clone(&new.durable));
        }
    }
    stands
}

/// Cut `node` off: its connections, its frames and every key of it that `named` or this node knows.
pub(super) fn remove_member(ctx: &TaskCtx, node: &NodeId, named: &[[u8; 32]], reason: &str) {
    // Every key the removal names, and every key this node has seen the member hold, so that no rotation before or after it escapes.
    let mut keys = named.to_vec();
    if let Some(seen) = ctx.peer_keys.pin().get(node) {
        keys.extend(seen.iter().copied());
    }
    if let Some(anchored) = ctx.peer_anchor_keys.pin().get(node) {
        keys.extend(anchored.iter().copied());
    }
    if let Some(standing) = ctx.key_standing.get(node) {
        keys.extend(standing.anchored.iter().flatten().copied());
    }
    ctx.removed.remove(node, keys);
    // The removal's half of the store-buffering litmus (#801's confirm round): every inserter into `peers` (the TCP Ping arm's
    // sender and piggybacked peers, SWIM's `BecameAlive`) stores `peers`, fences, then re-checks the set. With a `SeqCst` fence on
    // both sides, this clear sees an insert that missed the removal, or the insert's re-check sees the removal; without them both
    // can miss.
    std::sync::atomic::fence(Ordering::SeqCst);
    ctx.peers.pin().remove(node);
    // Evicted, not removed blind (#834's review): the task is signalled to exit, so it does not keep its established mTLS session
    // to the removed member, and the shards' cached sender goes `Closed` instead of feeding it.
    if let Some(writers) = ledger(ctx).writers.get() {
        mycelium_core::writer::evict_peer_writer(writers, node);
    }
    // And its control lane, an mTLS connection to the removed member.
    ctx.control_lane.evict(node);
    tracing::warn!(%node, %reason, "membership: member removed");
}

/// Check the value at `path` unless it has been, and count it.
fn judge(ctx: &TaskCtx, path: &str, bytes: &Bytes) {
    let s = ledger(ctx);
    if s.held.pin().get(path).is_some_and(|h| h.bytes == *bytes) {
        return;
    }
    let digest = sha256(bytes);
    if s.refused.pin().get(path) == Some(&digest) {
        return;
    }
    match check(ctx, Some(path), bytes) {
        Ok(record) => {
            if count(ctx, record, false) {
                s.refused.pin().remove(path);
            } else {
                // An earlier one than the one in force: known, and not looked at again.
                s.refused.pin().insert(path.to_string(), digest);
            }
        }
        Err(why) => {
            tracing::warn!(%path, reason = why.code(), "a record in the shared store that says what only an authority may say does not count: {why}");
            s.refused.pin().insert(path.to_string(), digest);
        }
    }
}

/// Go through the store once, for the kinds this node lists an authority for. Whether more waits.
fn ingest(ctx: &TaskCtx) -> bool {
    let (s, lists) = (ledger(ctx), lists(ctx));
    // The larger the pile, the more of it in one pass: each reads all of it.
    let most = super::ca_ended::slice(s.refused.len()).max(FRESH_PER_PASS);
    let (mut fresh, mut waiting, mut seen) = (0usize, false, HashSet::new());
    for (prefix, authorities) in [(MEMBERSHIP_REMOVED, &lists.membership), (CAPABILITY_POLICY_PREFIX, &lists.capability)] {
        if authorities.is_empty() {
            continue;
        }
        for (path, bytes) in crate::store::scan_kv_prefix(&ctx.kv_state, prefix) {
            let known = s.held.pin().get(&*path).is_some_and(|h| h.bytes == bytes) || s.refused.pin().get(&*path) == Some(&sha256(&bytes));
            if !known && fresh == most {
                waiting = true;
                continue;
            }
            fresh += usize::from(!known);
            judge(ctx, &path, &bytes);
            seen.insert(path);
        }
    }
    if !waiting {
        let refused = s.refused.pin();
        let gone: Vec<String> = refused.keys().filter(|p| !seen.contains(p.as_str())).cloned().collect();
        for path in gone {
            refused.remove(&path);
        }
    }
    waiting
}

/// Write back each counted record that the store holds no more, or holds another value for; how many. Run at the start and at
/// the periodic check. And try the journal again for one it has not taken.
pub(crate) fn republish(ctx: &TaskCtx) -> usize {
    let held: Vec<(String, Held)> = ledger(ctx).held.pin().iter().map(|(p, h)| (p.clone(), h.clone())).collect();
    let mut n = 0;
    for (path, h) in held {
        if mycelium_core::ops::kv_get(ctx, &path).as_ref() != Some(&h.bytes) {
            // Not with a new stamp: a later record that has not come here yet, by an authority's next key, must stand over this one.
            let _ = mycelium_core::ops::kv_put_back(ctx, path.into(), h.bytes.clone(), h.record.statement.issued_at_ms());
            n += 1;
        }
        if !h.durable.load(Ordering::Acquire) {
            ctx.identity_ledger.journal_standing(h.bytes.to_vec(), h.durable);
        }
    }
    if n > 0 {
        tracing::warn!(records = n, "wrote back records of an authority that were missing from the store or overwritten there");
    }
    n
}

/// Count what the journal and the store hold, and go on reading the store as it changes. **Run before this node takes a
/// connection**, so that no removed member gets one at a restart.
pub(crate) fn start(ctx: &Arc<TaskCtx>, writers: &Writers, shutdown: tokio::sync::watch::Receiver<bool>) {
    let s = ledger(ctx);
    let _ = s.writers.set(Arc::clone(writers));
    let journaled: Vec<Vec<u8>> = s.journaled.pin().iter().cloned().collect();
    s.journaled.pin().clear();
    if lists(ctx).membership.is_empty() && lists(ctx).capability.is_empty() {
        return;
    }
    for bytes in journaled {
        match check(ctx, None, &bytes) {
            Ok(record) => drop(count(ctx, record, true)),
            Err(why) => tracing::warn!(reason = why.code(), "a record in this node's journal no longer counts: {why}"),
        }
    }
    while ingest(ctx) {}
    // A member that joins meanwhile learns of it now, and not a round later.
    republish(ctx);
    let mut changes = [MEMBERSHIP_REMOVED, CAPABILITY_POLICY_PREFIX].map(|p| mycelium_core::ops::kv_subscribe_prefix(ctx, Arc::<str>::from(p)));
    let (task, mut shutdown) = (Arc::clone(ctx), shutdown);
    ctx.spawn_task(async move {
        let [removals, policies] = &mut changes;
        loop {
            tokio::select! {
                biased;
                _ = shutdown.wait_for(|v| *v) => return,
                changed = removals.changed() => if changed.is_err() { return },
                changed = policies.changed() => if changed.is_err() { return },
            }
            loop {
                let began = mycelium_core::sim_seam::mono_now_ns();
                let more = ingest(&task);
                // Half the time at most, whatever a member writes (as `start_identity_watcher`).
                let rest_ms = mycelium_core::sim_seam::mono_since(began).as_millis() as u64;
                if rest_ms > 0 {
                    tokio::select! {
                        biased;
                        _ = shutdown.wait_for(|v| *v) => return,
                        _ = mycelium_core::sim_seam::sleep_ms("standing/rest", rest_ms) => {}
                    }
                }
                if !more {
                    break;
                }
            }
        }
    });
}

/// **Carry a record made with `mycelium authority` into the fleet**: the file's text, checked here first. In force on this node when
/// it returns. Anybody may carry one, since it proves itself.
pub(crate) fn carry(ctx: &TaskCtx, text: &str) -> Result<StandingRecord, GossipError> {
    let err = |reason: String| GossipError::InvalidField { field: "record", reason };
    let record = StandingRecord::from_text(text).map_err(|why| err(why.to_string()))?;
    check_signed(ctx, &record).map_err(|why| err(why.to_string()))?;
    let (path, made) = (record.statement.path(), record.statement.issued_at_ms());
    if made > mycelium_core::sim_seam::wall_now_ms().saturating_add(skew_ms(ctx)) {
        return Err(err(format!("it is dated {}, which is still to come: set the clock where the authority signs", mycelium_core::tls::utc(made))));
    }
    if !count(ctx, record.clone(), false) && matches!(record.statement, Statement::Policy(_)) {
        let later = ledger(ctx).held.pin().get(&path).map_or(0, |h| h.record.statement.issued_at_ms());
        return Err(err(format!("a policy made later, {}, is in force for this capability", mycelium_core::tls::utc(later))));
    }
    // Said now, whenever it was made: over a deletion elsewhere that has not come here yet.
    let stands = ledger(ctx).held.pin().get(&path).map(|h| h.bytes.clone());
    if let Some(bytes) = stands.filter(|b| mycelium_core::ops::kv_get(ctx, &path).as_ref() != Some(b)) {
        let _ = mycelium_core::ops::kv_set_over(ctx, path.into(), bytes);
    }
    republish(ctx);
    Ok(record)
}

/// What authorities said that is in force at this node, in the order of the records' places.
#[cfg(feature = "gateway")]
pub(crate) fn in_force(ctx: &TaskCtx) -> Vec<StandingRecord> {
    ledger(ctx).held.pin().iter().map(|(path, h)| (path.clone(), h.record.clone())).collect::<std::collections::BTreeMap<_, _>>().into_values().collect()
}

/// What this node does with a capability, as its policies stand.
#[derive(Clone, Debug, PartialEq, Eq)]
#[cfg(feature = "compliance")]
pub(crate) enum Policy {
    /// None, or one that lifts an earlier: any member may provide it.
    Open,
    /// There is one in the store and this node lists no authority for policies: as [`Open`](Self::Open), and counted.
    Ignored,
    /// Only members with one of these roles.
    Roles(Vec<String>),
    /// One is there that no listed authority signed, and none that one did is known: nobody.
    Closed,
}

/// Read the policy for `namespace`/`name`.
#[cfg(feature = "compliance")]
pub(crate) fn policy(ctx: &TaskCtx, namespace: &str, name: &str) -> Policy {
    let path = format!("{CAPABILITY_POLICY_PREFIX}{namespace}/{name}");
    let stored = mycelium_core::ops::kv_get(ctx, &path);
    if lists(ctx).capability.is_empty() {
        return if stored.is_some() { Policy::Ignored } else { Policy::Open };
    }
    // One that has just come is judged now, and not when the task comes to it.
    if let Some(bytes) = &stored {
        judge(ctx, &path, bytes);
    }
    match ledger(ctx).held.pin().get(&path).map(|h| &h.record.statement) {
        Some(Statement::Policy(p)) if p.required_roles.is_empty() => Policy::Open,
        Some(Statement::Policy(p)) => Policy::Roles(p.required_roles.clone()),
        _ if stored.is_some() => Policy::Closed,
        _ => Policy::Open,
    }
}
