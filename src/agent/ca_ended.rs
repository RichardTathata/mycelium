//! **The keys the fleet's CA ended**: the reader of `sys/ca-revocation/` ([`SignedCaRevocation`]), and what a node keeps of it.
//!
//! The CA outranks every key it certified, so its word needs no rank, no date and no certificate: a record that a CA this node
//! trusts signed counts. It is remembered for good, with the identity journal under `[persistence]`, and stays counted when
//! that CA is trusted no longer.
//!
//! **What it does to the ended key's own revocations.** What a key ended stays ended when the CA ends that key, whatever stamp the
//! records bear: a stamp is what the thief writes, so an honest record cannot be told from a thief's by it. There is one
//! exception. A key first certified **after** the cut-off was never honestly in use, and nothing it ended stands
//! ([`Ends::upholds`]): that is a key dated ahead by a clock that was wrong, which would otherwise end the live one on its date.
//! A key ends only keys certified before it, so a live key issued since is out of the thief's reach either way. Every reader
//! decides this from the certificates alone, so the order the records arrive in does not matter.
//!
//! **Hiding.** Anybody can put a tombstone over a record. Each member that counted it writes it back at its next periodic
//! check, where it is missing, and the store's copy is only for members that do not know it yet.

use super::revocation::hex32;
use super::TaskCtx;
use crate::error::GossipError;
use crate::node_id::NodeId;
use mycelium_core::removal::{KeyEnd, RevocationKind};
use mycelium_core::tls::ca_revocation::{SignedCaRevocation, CA_REVOCATION_PREFIX};
use mycelium_core::tls::{sha256, NodeTls};
use std::collections::{HashMap, HashSet};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::Arc;

/// Signatures checked for one node while others wait for the judging. When more wait, another pass follows by itself
/// (`IdentityLedger::more`), and checks as many as [`slice`] says before it takes that lock.
const FRESH_PER_PASS: usize = 64;

/// **How many records of one node a pass checks for the first time, before it takes the judging lock**: a quarter of those it knows,
/// or none where [`FRESH_PER_PASS`] is as many. Each pass reads the whole pile, so with a fixed number the time would grow with the
/// square of the pile.
pub(crate) fn slice(known: usize) -> usize {
    if known / 4 > FRESH_PER_PASS { known / 4 } else { 0 }
}

/// A record this node has counted, and whether the journal holds it.
#[derive(Clone)]
struct Held {
    record: SignedCaRevocation,
    durable: Arc<AtomicBool>,
}

/// The CA's revocations this node has counted, by node, each once.
#[derive(Default)]
pub(crate) struct CaEnded {
    by_node: papaya::HashMap<NodeId, Vec<Held>>,
    /// The store's records that no CA here signed.
    pub(super) refused: Judged<()>,
}

/// What this node found when it checked a node's records, by the hash of path and bytes. **It covers exactly the records the last
/// pass saw**, so it is as large as what the store holds, and no pile of junk pushes out what is known of the rest.
pub(crate) struct Judged<T>(papaya::HashMap<NodeId, Arc<Verdicts<T>>>);

/// One node's, by the hash of path and bytes.
pub(crate) type Verdicts<T> = HashMap<[u8; 32], Verdict<T>>;

impl<T> Default for Judged<T> {
    fn default() -> Self {
        Self(papaya::HashMap::default())
    }
}

#[derive(Clone, Copy)]
pub(crate) struct Verdict<T> {
    /// The roots generation it was reached under.
    pub(crate) generation: u64,
    /// When to look again, ms: for a certificate dated ahead of the clock. `u64::MAX` for never.
    pub(crate) again_ms: u64,
    pub(crate) said: T,
}

impl<T> Verdict<T> {
    pub(crate) fn holds(&self, generation: u64, now_ms: u64) -> bool {
        self.generation == generation && now_ms < self.again_ms
    }
}

impl<T> Judged<T> {
    pub(crate) fn of(&self, node: &NodeId) -> Arc<Verdicts<T>> {
        self.0.pin().get(node).cloned().unwrap_or_default()
    }

    /// Forget the nodes that are not among `visited`: a fold comes to them no more, since nothing in the store or the memory names them.
    pub(crate) fn only(&self, visited: &HashSet<&NodeId>) {
        let maps = self.0.pin();
        for node in maps.keys().filter(|node| !visited.contains(node)).cloned().collect::<Vec<_>>() {
            maps.remove(&node);
        }
    }

    #[cfg(test)]
    pub(super) fn nodes_for_test(&self) -> usize {
        self.0.len()
    }

    pub(crate) fn keep(&self, node: &NodeId, seen: Verdicts<T>) {
        if seen.is_empty() { self.0.pin().remove(node); } else { self.0.pin().insert(node.clone(), Arc::new(seen)); }
    }
}

/// One node's keys the CA ended, and since when.
#[derive(Clone, Debug, Default)]
pub(crate) struct Ends(HashMap<[u8; 32], KeyEnd>);

impl Ends {
    pub(crate) fn all(&self) -> &HashMap<[u8; 32], KeyEnd> {
        &self.0
    }

    /// Whether what `revoker` ended stands, though the CA may have ended `revoker` since. `revoker_first_ms`: when the CA first
    /// certified it. The keys it ended were certified before that, so by the cut-off as well.
    pub(crate) fn upholds(&self, revoker: &[u8; 32], revoker_first_ms: u64) -> bool {
        self.0.get(revoker).is_none_or(|end| mycelium_core::hlc::pack(revoker_first_ms, 0) <= end.cut_off)
    }
}

impl CaEnded {
    pub(crate) fn of(&self, node: &NodeId) -> Ends {
        let mut out: HashMap<[u8; 32], KeyEnd> = HashMap::new();
        for r in self.by_node.pin().get(node).into_iter().flatten().map(|h| &h.record) {
            out.entry(r.revocation.revoked_key).and_modify(|e| *e = e.and(r.end())).or_insert(r.end());
        }
        Ends(out)
    }

    /// Those records, in one order everywhere.
    pub(crate) fn records(&self, node: &NodeId) -> Vec<SignedCaRevocation> {
        let mut all: Vec<_> = self.by_node.pin().get(node).into_iter().flatten().map(|h| h.record.clone()).collect();
        all.sort_by_cached_key(SignedCaRevocation::path);
        all
    }

    #[cfg(test)]
    pub(super) fn add_for_test(&self, text: &str) {
        self.add(&SignedCaRevocation::from_pem(text).unwrap(), true);
    }

    #[cfg(test)]
    pub(super) fn all_on_disk_for_test(&self) -> bool {
        self.by_node.pin().values().flatten().all(|h| h.durable.load(Ordering::Acquire))
    }

    pub(crate) fn nodes(&self) -> Vec<NodeId> {
        self.by_node.pin().keys().cloned().collect()
    }

    /// Count `r`, whose signature has been checked, now or before it was journaled. When it is new here, the mark that says
    /// whether the journal holds it (`durable`).
    pub(crate) fn add(&self, r: &SignedCaRevocation, durable: bool) -> Option<Arc<AtomicBool>> {
        let new = Held { record: r.clone(), durable: Arc::new(AtomicBool::new(durable)) };
        let mut added = false;
        self.by_node.pin().compute(r.revocation.node_id.clone(), |held| {
            let held = held.map(|(_, v)| v.as_slice()).unwrap_or_default();
            added = !held.iter().any(|h| h.record == *r);
            if added { papaya::Operation::Insert([held, std::slice::from_ref(&new)].concat()) } else { papaya::Operation::Abort(()) }
        });
        added.then_some(new.durable)
    }
}

/// Count the store's records for `node` that a CA this node trusts signed; how the CA ended the node's keys. `ahead`: what
/// [`check_ahead`] found.
pub(crate) fn take_up(ctx: &TaskCtx, tls: &NodeTls, node: &NodeId, ahead: &Verdicts<()>) -> Ends {
    let ledger = &ctx.identity_ledger;
    let (seen, waiting) = look(ctx, tls, node, ahead, FRESH_PER_PASS);
    ledger.ca_ended.refused.keep(node, seen);
    if waiting > 0 {
        ledger.over_cap.fetch_add(waiting, Ordering::Relaxed);
        ledger.more.notify_one();
    }
    ledger.ca_ended.of(node)
}

/// Where a large pile is known for `node`, check the next [`slice`] of it, holding no lock.
pub(crate) fn check_ahead(ctx: &TaskCtx, tls: &NodeTls, node: &NodeId) -> Verdicts<()> {
    match slice(ctx.identity_ledger.ca_ended.refused.of(node).len()) {
        0 => HashMap::new(),
        most => look(ctx, tls, node, &HashMap::new(), most).0,
    }
}

/// Count the genuine records in the store and say which are not, with at most `most` signatures; and how many are left. A value that
/// is no such record, or lies at another path than its own, costs a parse and no signature.
fn look(ctx: &TaskCtx, tls: &NodeTls, node: &NodeId, ahead: &Verdicts<()>, most: usize) -> (Verdicts<()>, u64) {
    let (held, generation, now) = (&ctx.identity_ledger.ca_ended, tls.roots_generation(), mycelium_core::sim_seam::wall_now_ms());
    let counted: HashSet<String> = held.records(node).iter().map(SignedCaRevocation::path).collect();
    let (before, mut seen, mut fresh, mut waiting) = (held.refused.of(node), HashMap::new(), 0usize, 0u64);
    for (path, bytes) in crate::store::scan_kv_prefix(&ctx.kv_state, &format!("{CA_REVOCATION_PREFIX}{node}/")) {
        if counted.contains(&*path) {
            continue;
        }
        let digest = sha256(&[path.as_bytes(), &[0], &bytes].concat());
        if let Some(known) = [&*before, ahead].iter().filter_map(|m| m.get(&digest)).find(|v| v.holds(generation, now)) {
            seen.insert(digest, *known);
            continue;
        }
        let read = SignedCaRevocation::decode(&bytes).ok().filter(|r| r.revocation.node_id == *node && r.path() == *path);
        let (at, signed) = match &read {
            Some(_) if fresh == most => {
                waiting += 1;
                continue;
            }
            Some(r) => {
                fresh += 1;
                tls.verify_ca_revocation(r)
            }
            None => (generation, false),
        };
        match read.filter(|_| signed) {
            Some(r) => count(ctx, tls, &r),
            None => drop(seen.insert(digest, Verdict { generation: at, again_ms: u64::MAX, said: () })),
        }
    }
    (seen, waiting)
}

fn count(ctx: &TaskCtx, tls: &NodeTls, signed: &SignedCaRevocation) {
    let Some(durable) = ctx.identity_ledger.ca_ended.add(signed, false) else { return };
    ctx.identity_ledger.journal_ca_record(signed.encode(), durable);
    let r = &signed.revocation;
    let (node, key, since_ms) = (&r.node_id, hex32(&r.revoked_key), mycelium_core::hlc::physical_ms(r.cut_off));
    if *node == ctx.node_id && r.revoked_key == tls.verifying_key_bytes() {
        tracing::error!(%node, %key, since_ms, as_what = r.kind.as_str(), "the fleet's CA revoked THIS NODE'S KEY: no member accepts anything it signs. Issue a new key (`mycelium tls issue`), and restart with it");
    } else if r.kind == RevocationKind::Stolen {
        tracing::warn!(%node, %key, since_ms, "identity key called stolen by the fleet's CA: it no longer verifies");
    } else {
        tracing::info!(%node, %key, since_ms, "identity key retired by the fleet's CA: it no longer verifies for live use");
    }
}

/// Write back each counted record the store does not hold; how many. Run at the periodic check: the first member there writes
/// it, and the others then find it. And try the journal again for one it has not taken.
pub(crate) fn republish(ctx: &TaskCtx) -> usize {
    let held = &ctx.identity_ledger.ca_ended;
    let mut n = 0;
    for r in held.nodes().iter().flat_map(|node| held.records(node)) {
        n += usize::from(write(ctx, &r));
    }
    for h in held.by_node.pin().values().flatten().filter(|h| !h.durable.load(Ordering::Acquire)) {
        ctx.identity_ledger.journal_ca_record(h.record.encode(), Arc::clone(&h.durable));
    }
    if n > 0 {
        tracing::warn!(records = n, "wrote back revocations by the fleet's CA that were missing from the store");
    }
    n
}

/// Put `r` at its path unless it is there.
fn write(ctx: &TaskCtx, r: &SignedCaRevocation) -> bool {
    let (path, bytes) = (r.path(), r.encode());
    let missing = mycelium_core::ops::kv_get(ctx, &path).as_deref() != Some(bytes.as_slice());
    if missing {
        let _ = mycelium_core::ops::kv_set_over(ctx, path.into(), bytes.into());
    }
    missing
}

/// **Carry a revocation made by the CA into the fleet** (`mycelium identity carry`): the file's text, checked here first. In force
/// on this node when it returns; it blocks until a fold has run. Anybody may carry one, since it proves itself.
pub(crate) fn carry(ctx: &TaskCtx, text: &str) -> Result<SignedCaRevocation, GossipError> {
    let err = |reason: String| GossipError::InvalidField { field: "revocation", reason };
    let tls = ctx.tls.get().ok_or_else(|| err("a revocation needs the tls identity (set GossipConfig::tls)".into()))?;
    let r = SignedCaRevocation::from_pem(text).map_err(&err)?;
    if !tls.verify_ca_revocation(&r).1 {
        return Err(err("no CA that this node trusts signed it: it is another fleet's, or was changed".into()));
    }
    write(ctx, &r);
    // Counted here, and not when a fold comes to it: it has just been checked, and others may lie before it in the store.
    count(ctx, tls, &r);
    super::revocation::refresh_through(ctx);
    Ok(r)
}
