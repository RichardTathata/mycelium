//! **The standing records this node counts**: members removed, and who may provide a capability
//! ([`mycelium_core::tls::standing`]).
//!
//! **One counts when a key on this node's list signed it** (`GossipConfig::membership_authorities`, `capability_authorities`).
//! For each key the latest about one thing is kept, in memory and in the identity journal: so nothing a member writes in the
//! shared store takes it back, and what one key signed does not fall with another key. A member is removed while any listed key
//! says so; of policies the latest stands.
//!
//! **In the store each record lies under its own digest** ([`StandingRecord::path`]), so its key cannot be occupied before it is made.
//! A member can delete it there afterwards, with a stamp nothing gets past. Whoever has counted it then writes a copy beside it,
//! under an ending drawn at random. Two ways round remain: a node that joins while no copy is in the store does not learn of it
//! until the next one is written, and neither does one that lost its journal.
//!
//! **What no listed key signed is read as absent, and counted.** It lies beside the genuine record and not in its place, so it hides
//! nothing; and if it closed a capability, any member could close every one that has no policy. Two things close a capability
//! without a policy in force, and no member can bring about either: this node's own journal holds one it counted, by a key that is no longer
//! on its list, as after an authority's key was stolen, and no listed key has spoken of the capability; or a listed key did sign one,
//! and it is dated ahead of this node's clock.
//!
//! The list is read at the start and this node's fleet never changes, so what was found of a value stands for as long as the value
//! is the same, unless it was dated ahead. Each is checked once.

use super::record_memory::turns;
use super::TaskCtx;
use crate::node_id::NodeId;
use crate::signal::kv_ns::MEMBERSHIP_REMOVED;
use bytes::Bytes;
use mycelium_core::error::GossipError;
use mycelium_core::sig::KeyId;
use mycelium_core::tls::sha256;
use mycelium_core::tls::standing::{parse_authority, StandingRecord, StandingRefused, Statement, CAPABILITY_POLICY_PREFIX, MAX_STANDING_RECORD};
use std::collections::{HashMap, HashSet};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, OnceLock};

type Writers = Arc<papaya::HashMap<NodeId, mycelium_core::writer::WriterEntry>>;

/// Values checked for the first time in one pass over the store. When more wait, another pass follows.
const FRESH_PER_PASS: usize = 64;
/// How often the store is read without a change in it, for the values that were dated ahead.
const AGAIN_MS: u64 = 60_000;
/// Refused values are named in the log at most this often.
const NAMED_EVERY_NS: u64 = 10_000_000_000;
/// Stands for the digest of a value longer than any record, which is not hashed.
const TOO_LONG: [u8; 32] = [0; 32];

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
    /// What counts: for each place and each key that signed about it, the latest.
    held: papaya::HashMap<(String, KeyId), Held>,
    /// Every record that was checked and found good, by digest, with its path: also those that a later one of the same key replaced.
    good: papaya::HashMap<[u8; 32], String>,
    /// Values in the store that do not count, by path: the value's digest, and until when that holds (ms since 1970).
    refused: papaya::HashMap<String, ([u8; 32], u64)>,
    /// Places of capabilities for which the store holds something that does not count.
    unproven: arc_swap::ArcSwap<HashSet<String>>,
    /// Places of capabilities with a policy in the store that a listed key signed and that is dated ahead of this node's clock.
    ahead: arc_swap::ArcSwap<HashSet<String>>,
    /// Places of capabilities whose latest policy in the journal is by a key that is not listed now, and was not open to everybody.
    lapsed: papaya::HashSet<String>,
    /// When refused values were last named in the log (monotonic ns, 0 for never), and how many were not since.
    named_at: std::sync::atomic::AtomicU64,
    unnamed: std::sync::atomic::AtomicU64,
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
    #[cfg(test)]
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

/// This node's fleet, and the keys it lists for what `record` says.
fn vouching<'a>(ctx: &'a TaskCtx, record: &StandingRecord) -> Result<(mycelium_core::sig::FleetId, &'a [KeyId]), StandingRefused> {
    let fleet = ctx.tls.get().map(|t| t.fleet());
    #[cfg(test)]
    let fleet = fleet.or(ledger(ctx).fleet_for_test.get().copied());
    let Some(fleet) = fleet else { return Err(StandingRefused::Malformed("this node has no identity, and so no fleet")) };
    Ok((fleet, match &record.statement {
        Statement::Removal(_) => &lists(ctx).membership,
        Statement::Policy(_) => &lists(ctx).capability,
    }))
}

/// Check who signed `record`.
fn check(ctx: &TaskCtx, record: &StandingRecord) -> Result<(), StandingRefused> {
    let (fleet, authorities) = vouching(ctx, record)?;
    #[cfg(test)]
    ledger(ctx).checked.fetch_add(1, Ordering::Relaxed);
    record.check(fleet, authorities)
}

/// As [`check`], for a record that comes in now: one dated ahead would stand over every later one.
fn check_new(ctx: &TaskCtx, record: &StandingRecord) -> Result<(), StandingRefused> {
    check(ctx, record)?;
    let made = record.statement.issued_at_ms();
    if made > mycelium_core::sim_seam::wall_now_ms().saturating_add(skew_ms(ctx)) { Err(StandingRefused::Ahead(made)) } else { Ok(()) }
}

/// Of two, the one made later stands; of two made at once, the same one everywhere.
fn rank(h: &Held) -> (u64, [u8; 32]) {
    (h.record.statement.issued_at_ms(), sha256(&h.bytes))
}

/// What counts about `place`, one for each listed key that signed about it.
fn about(ctx: &TaskCtx, authorities: &[KeyId], place: &str) -> Vec<Held> {
    let held = ledger(ctx).held.pin();
    authorities.iter().filter_map(|k| held.get(&(place.to_string(), *k)).cloned()).collect()
}

/// Count `record`, which has been checked. `durable` when it came from the journal. Whether it is now the latest of its key.
fn count(ctx: &TaskCtx, record: StandingRecord, durable: bool) -> bool {
    let Ok(signer) = record.signer() else { return false };
    let bytes = Bytes::from(record.encode());
    ledger(ctx).good.pin().insert(sha256(&bytes), record.path());
    let new = Held { record, bytes, durable: Arc::new(AtomicBool::new(durable)) };
    let (mut added, mut stands) = (false, false);
    ledger(ctx).held.pin().compute((new.record.statement.place(), signer), |held| {
        added = held.is_none_or(|(_, held)| rank(&new) > rank(held));
        stands = added || held.is_some_and(|(_, held)| held.bytes == new.bytes);
        if added { papaya::Operation::Insert(new.clone()) } else { papaya::Operation::Abort(()) }
    });
    if added {
        match &new.record.statement {
            Statement::Removal(r) => remove_member(ctx, &r.node, &r.keys, &r.reason),
            Statement::Policy(p) => tracing::info!(capability = %format!("{}/{}", p.namespace, p.name), roles = ?p.required_roles, "a policy over who may provide a capability counts"),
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
    if *node == ctx.node_id {
        tracing::error!(%node, %reason, "THIS NODE has been removed from its fleet, for good: no member takes a connection, a write or a call of it any more. \
            Stop it. This machine can join again only as a node of another name, with a certificate for that");
    } else {
        tracing::warn!(%node, %reason, "membership: member removed");
    }
}

/// Whether `path` is where the good record of `digest` may lie: its own path, or a copy beside it.
fn lies_well(ctx: &TaskCtx, path: &str, digest: &[u8; 32]) -> bool {
    ledger(ctx).good.pin().get(digest).is_some_and(|own| path.strip_prefix(own.as_str()).is_some_and(|rest| rest.is_empty() || rest.starts_with('/')))
}

/// The record that `bytes` at `path` is, as far as that shows **without a signature**: it reads, lies at its own place, and names this
/// fleet and a key that this node lists.
fn screened(ctx: &TaskCtx, path: &str, bytes: &Bytes) -> Result<StandingRecord, StandingRefused> {
    let record = StandingRecord::decode(bytes)?;
    if !path.strip_prefix(record.path().as_str()).is_some_and(|rest| rest.is_empty() || rest.starts_with('/')) {
        return Err(StandingRefused::Malformed("it lies at another place than its own"));
    }
    let (fleet, authorities) = vouching(ctx, &record)?;
    record.names(fleet, authorities).map(|()| record)
}

/// The capability's place that `path` lies at or below, if it is one.
fn capability_place(path: &str) -> Option<String> {
    let mut parts = path.strip_prefix(CAPABILITY_POLICY_PREFIX)?.splitn(3, '/');
    Some(format!("{CAPABILITY_POLICY_PREFIX}{}/{}", parts.next()?, parts.next()?))
}

/// Go through the store once. Whether more waits. Only [`start`] and its one task run it.
///
/// **Nobody keeps it from a record for long.** A value whose signature need not be looked at is refused at once and takes no one's turn;
/// one that is too long is not even hashed. Of the others a pass checks a quarter of the pile, and which ones is drawn at each
/// ([`turns`]); removals and policies each have their own. So a record has one chance in four at every pass, whatever a member
/// writes and wherever it sorts.
pub(super) fn ingest(ctx: &TaskCtx) -> bool {
    let (s, lists, now) = (ledger(ctx), lists(ctx), mycelium_core::sim_seam::wall_now_ms());
    let (mut more, mut seen, mut unproven) = (false, HashSet::new(), HashSet::new());
    let mut named: Option<(String, StandingRefused, usize)> = None;
    let mut refuse = |path: &str, digest: [u8; 32], why: StandingRefused| {
        let until = if let StandingRefused::Ahead(made) = why { made.saturating_sub(skew_ms(ctx)) } else { u64::MAX };
        s.refused.pin().insert(path.to_string(), (digest, until));
        named.get_or_insert_with(|| (path.to_string(), why, 0)).2 += 1;
    };
    for (prefix, authorities) in [(MEMBERSHIP_REMOVED, &lists.membership), (CAPABILITY_POLICY_PREFIX, &lists.capability)] {
        let values = if authorities.is_empty() && prefix == MEMBERSHIP_REMOVED { Vec::new() } else { crate::store::scan_kv_prefix(&ctx.kv_state, prefix) };
        let most = (values.len() / 4).max(FRESH_PER_PASS);
        // What the store holds that does not count: refused, or this node lists nobody who could vouch for it.
        let mut here: HashSet<Arc<str>> = HashSet::new();
        let mut waiting = Vec::new();
        for (path, bytes) in values {
            if !authorities.is_empty() {
                let digest = if bytes.len() > MAX_STANDING_RECORD { TOO_LONG } else { sha256(&bytes) };
                if lies_well(ctx, &path, &digest) {
                    continue;
                }
                if !s.refused.pin().get(&*path).is_some_and(|(d, until)| *d == digest && now < *until) {
                    match screened(ctx, &path, &bytes) {
                        Ok(record) => waiting.push((Arc::clone(&path), digest, record)),
                        Err(why) => refuse(&path, digest, why),
                    }
                }
            }
            here.insert(path);
        }
        turns(&mut waiting, most);
        more |= waiting.len() > most;
        for (path, _, _) in waiting.iter().skip(most) {
            // Not read yet: as one that has not arrived.
            here.remove(path);
            seen.insert(Arc::clone(path));
        }
        for (path, digest, record) in waiting.into_iter().take(most) {
            match check_new(ctx, &record) {
                Ok(()) => {
                    count(ctx, record, false);
                    here.remove(&path);
                }
                Err(why) => refuse(&path, digest, why),
            }
        }
        unproven.extend(here.iter().filter_map(|path| capability_place(path)));
        seen.extend(here);
    }
    let refused = s.refused.pin();
    let gone: Vec<String> = refused.keys().filter(|p| !seen.contains(p.as_str())).cloned().collect();
    for path in gone {
        refused.remove(&path);
    }
    // Only these are looked at again when their time comes, and only a listed key can have made one.
    s.ahead.store(Arc::new(refused.iter().filter(|(_, (_, until))| *until != u64::MAX).filter_map(|(path, _)| capability_place(path)).collect()));
    s.unproven.store(Arc::new(unproven));
    if let Some((path, why, n)) = named {
        name_refused(ctx, &path, &why, n);
    }
    more
}

/// Say that `n` values do not count, and of one why: at most once in [`NAMED_EVERY_NS`], since a member can write them without end.
fn name_refused(ctx: &TaskCtx, path: &str, why: &StandingRefused, n: usize) {
    let (s, now) = (ledger(ctx), mycelium_core::sim_seam::mono_now_ns().max(1));
    let n = s.unnamed.fetch_add(n as u64, Ordering::Relaxed) + n as u64;
    let last = s.named_at.load(Ordering::Relaxed);
    if last == 0 || now.saturating_sub(last) >= NAMED_EVERY_NS {
        s.named_at.store(now, Ordering::Relaxed);
        s.unnamed.store(0, Ordering::Relaxed);
        tracing::warn!(%path, reason = why.code(), values = n, "values in the shared store say what only an authority may say, and do not count; this one: {why}");
    }
}

/// Write `h` to the store at its own path, or beside it where a stamp stands there that none of today gets past. Whether the store
/// has it then.
fn write(ctx: &TaskCtx, h: &Held) -> bool {
    let mut path = h.record.path();
    let stuck = ctx.kv_state.store.pin().get(path.as_str()).is_some_and(|e| {
        mycelium_core::hlc::physical_ms(e.timestamp) > mycelium_core::sim_seam::wall_now_ms().saturating_add(skew_ms(ctx))
    });
    if stuck {
        // Empty without a source of randomness: no copy then, rather than one at a key that can be known.
        let ending = mycelium_core::sim_seam::input("standing/copy-ending", "os_random_u64", || mycelium_core::sim_seam::os_random_u64().map(|n| format!("{n:016x}")).unwrap_or_default());
        if ending.is_empty() {
            return false;
        }
        path = format!("{path}/{ending}");
    }
    let _ = mycelium_core::ops::kv_set_over(ctx, path.as_str().into(), h.bytes.clone());
    mycelium_core::ops::kv_get(ctx, &path).as_ref() == Some(&h.bytes)
}

/// Delete the copy at `path`, **at the stamp it has**: a deletion wins over a value of the same stamp, so one that a member wrote at the
/// last stamp there is goes too, once and for good.
fn clear(ctx: &TaskCtx, path: Arc<str>) {
    let stamp = ctx.kv_state.store.pin().get(&*path).map(|e| e.timestamp);
    if let Some(stamp) = stamp {
        let _ = mycelium_core::ops::kv_delete_held(ctx, path, stamp);
    }
}

/// Write back each record that counts and of which the store holds no copy; how many. Clear the copies that are too many, and the
/// records that a later one of the same key replaced. Run at the start and at the periodic check. And try the journal again for one
/// it has not taken.
pub(crate) fn republish(ctx: &TaskCtx) -> usize {
    let held: Vec<Held> = ledger(ctx).held.pin().values().cloned().collect();
    if held.is_empty() {
        return 0;
    }
    let mut copies: HashMap<[u8; 32], Vec<Arc<str>>> = HashMap::new();
    for prefix in [MEMBERSHIP_REMOVED, CAPABILITY_POLICY_PREFIX] {
        // In key order, so that every node leaves the same copy.
        for (path, bytes) in crate::store::scan_kv_prefix(&ctx.kv_state, prefix).into_iter().filter(|(_, b)| b.len() <= MAX_STANDING_RECORD) {
            let digest = sha256(&bytes);
            if lies_well(ctx, &path, &digest) {
                copies.entry(digest).or_default().push(path);
            }
        }
    }
    let (mut n, mut lost) = (0, 0);
    for h in &held {
        match copies.remove(&sha256(&h.bytes)) {
            None if write(ctx, h) => n += 1,
            None => lost += 1,
            Some(paths) => {
                for path in paths.into_iter().skip(1) {
                    clear(ctx, path);
                }
            }
        }
        if !h.durable.load(Ordering::Acquire) {
            ctx.identity_ledger.journal_standing(h.bytes.to_vec(), Arc::clone(&h.durable));
        }
    }
    for path in copies.into_values().flatten() {
        clear(ctx, path);
    }
    if n > 0 {
        tracing::warn!(records = n, "wrote back records of an authority that were missing from the store");
    }
    if lost > 0 {
        tracing::error!(records = lost, "this node's store does not take records of an authority that count here: no other node learns of them from it");
    }
    n
}

/// The record in the journal that the key `by`, which is not listed now, did sign for this fleet.
fn once_counted(ctx: &TaskCtx, bytes: &[u8], by: KeyId) -> Option<Held> {
    let record = StandingRecord::decode(bytes).ok()?;
    let (fleet, _) = vouching(ctx, &record).ok()?;
    record.check(fleet, &[by]).ok()?;
    Some(Held { record, bytes: Bytes::copy_from_slice(bytes), durable: Arc::new(AtomicBool::new(true)) })
}

/// Count what the journal and the store hold, and go on reading the store as it changes. **Run before this node takes a
/// connection**, so that no removed member gets one at a restart.
pub(crate) fn start(ctx: &Arc<TaskCtx>, writers: &Writers, shutdown: tokio::sync::watch::Receiver<bool>) {
    let s = ledger(ctx);
    let _ = s.writers.set(Arc::clone(writers));
    let journaled: Vec<Vec<u8>> = s.journaled.pin().iter().cloned().collect();
    s.journaled.pin().clear();
    let mut lapsed: HashMap<String, Held> = HashMap::new();
    for bytes in journaled {
        match StandingRecord::decode(&bytes).and_then(|r| check(ctx, &r).map(|()| r)) {
            Ok(record) => drop(count(ctx, record, true)),
            Err(StandingRefused::NotListed(by)) => {
                tracing::warn!("a record in this node's journal no longer counts: pair:{by} signed it, which is not on the list now");
                if let Some(h) = once_counted(ctx, &bytes, by) {
                    let latest = lapsed.entry(h.record.statement.place()).or_insert_with(|| h.clone());
                    if rank(&h) > rank(latest) {
                        *latest = h;
                    }
                }
            }
            Err(why) => tracing::warn!(reason = why.code(), "a record in this node's journal no longer counts: {why}"),
        }
    }
    for (place, h) in lapsed {
        if matches!(&h.record.statement, Statement::Policy(p) if !p.required_roles.is_empty()) {
            s.lapsed.pin().insert(place);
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
                _ = mycelium_core::sim_seam::sleep_ms("standing/again", AGAIN_MS) => {}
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

/// What came of [carrying](crate::GossipAgent::carry_standing_record) a record.
#[derive(Clone, Debug, PartialEq, Eq)]
#[non_exhaustive]
pub struct Carried {
    pub record: StandingRecord,
    /// Whether it is the one that stands: `false` where this node has a later one of the same key about the same.
    pub in_force: bool,
    /// Whether this node's shared store took it. If not, no other node learns of it from here, and it is handed to each.
    pub stored: bool,
}

/// **Carry a record made with `mycelium authority` into the fleet**: the file's text, checked here first. In force on this node when
/// it returns. Anybody may carry one, since it proves itself.
pub(crate) fn carry(ctx: &TaskCtx, text: &str) -> Result<Carried, GossipError> {
    let err = |reason: String| GossipError::InvalidField { field: "record", reason };
    let record = StandingRecord::from_text(text).map_err(|why| err(why.to_string()))?;
    check_new(ctx, &record).map_err(|why| err(why.to_string()))?;
    let (place, made) = (record.statement.place(), record.statement.issued_at_ms());
    if let Statement::Policy(_) = record.statement
        && let Some(later) = about(ctx, &lists(ctx).capability, &place).iter().map(|h| h.record.statement.issued_at_ms()).max().filter(|ms| *ms > made)
    {
        return Err(err(format!("a policy made later, {}, is in force for this capability", mycelium_core::tls::utc(later))));
    }
    let in_force = count(ctx, record.clone(), false);
    let bytes = Bytes::from(record.encode());
    let stored = !in_force
        || mycelium_core::ops::kv_get(ctx, &record.path()).as_ref() == Some(&bytes)
        || write(ctx, &Held { record: record.clone(), bytes, durable: Arc::default() });
    Ok(Carried { record, in_force, stored })
}

/// What authorities said that counts at this node, in the order of the records' places, and whether each is in force: of policies
/// for one capability the latest is.
#[cfg(feature = "gateway")]
pub(crate) fn counted(ctx: &TaskCtx) -> Vec<(StandingRecord, bool)> {
    let held: std::collections::BTreeMap<String, Held> = ledger(ctx).held.pin().values().map(|h| (h.record.path(), h.clone())).collect();
    let mut latest: HashMap<String, (u64, [u8; 32])> = HashMap::new();
    for h in held.values() {
        let top = latest.entry(h.record.statement.place()).or_insert_with(|| rank(h));
        *top = (*top).max(rank(h));
    }
    held.into_values().map(|h| {
        let in_force = matches!(h.record.statement, Statement::Removal(_)) || latest[&h.record.statement.place()] == rank(&h);
        (h.record, in_force)
    }).collect()
}

/// What this node does with a capability, as its policies stand.
#[derive(Clone, Debug, PartialEq, Eq)]
#[cfg(feature = "compliance")]
pub(crate) enum Policy {
    /// None, or one that lifts an earlier: any member may provide it.
    Open,
    /// None in force, and the store holds something in the place of one that no listed authority signed: as [`Open`](Self::Open), and
    /// counted.
    Ignored,
    /// Only members with one of these roles.
    Roles(Vec<String>),
    /// None in force, and nobody: this node counted one by a key that is no longer listed, or a listed key signed one that is dated ahead
    /// of its clock.
    Closed,
}

/// Read the policy for `namespace`/`name`.
#[cfg(feature = "compliance")]
pub(crate) fn policy(ctx: &TaskCtx, namespace: &str, name: &str) -> Policy {
    let place = format!("{CAPABILITY_POLICY_PREFIX}{namespace}/{name}");
    let authorities = &lists(ctx).capability;
    let latest = about(ctx, authorities, &place).into_iter().max_by_key(rank);
    match latest.map(|h| h.record.statement) {
        Some(Statement::Policy(p)) if p.required_roles.is_empty() => Policy::Open,
        Some(Statement::Policy(p)) => Policy::Roles(p.required_roles),
        _ if !authorities.is_empty() && (ledger(ctx).lapsed.pin().contains(&place) || ledger(ctx).ahead.load().contains(&place)) => Policy::Closed,
        _ if ledger(ctx).unproven.load().contains(&place) => Policy::Ignored,
        _ => Policy::Open,
    }
}
