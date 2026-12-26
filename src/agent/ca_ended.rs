//! **The keys the fleet's CA ended**: the reader of `sys/ca-revocation/` ([`SignedCaRevocation`]), and what a node keeps of it.
//!
//! The CA outranks every key it certified, so its word needs no rank, no date and no certificate: a record that a CA this node
//! trusts signed counts. It is remembered for good, with the identity journal under `[persistence]`, and stays counted when
//! that CA is trusted no longer.
//!
//! **What it does to the ended key's own revocations.** A thief who holds a later key would otherwise end the live one with it.
//! So a revocation signed by a key the CA ended counts only if it says it was made by the cut-off, and the key it ends was
//! certified before that ([`Ends::upholds`]). The thief can write any stamp, but cannot make the CA have certified the live key
//! before the theft. What the honest node ended with that key before the cut-off stays ended. Every reader decides this from the
//! records alone, so the order they arrive in does not matter.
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
use std::collections::HashMap;
use std::sync::atomic::Ordering;

/// Records checked for the first time in one pass over a node; the others wait for the next.
const FRESH_PER_PASS: usize = 64;
/// Records remembered as checked. Emptied when full.
const JUDGED_MAX: usize = 4_096;

/// The CA's revocations this node has counted, by node, each once.
#[derive(Default)]
pub(crate) struct CaEnded {
    by_node: papaya::HashMap<NodeId, Vec<SignedCaRevocation>>,
    /// Records of the store that no CA here signed, by the hash of path and bytes, and the roots generation that said so.
    refused: papaya::HashMap<[u8; 32], u64>,
}

/// One node's keys the CA ended, and since when.
#[derive(Clone, Debug, Default)]
pub(crate) struct Ends(HashMap<[u8; 32], KeyEnd>);

impl Ends {
    pub(crate) fn all(&self) -> &HashMap<[u8; 32], KeyEnd> {
        &self.0
    }

    /// Whether a revocation that `revoker` signed and stamped `stamp` stands: `false` when the CA ended `revoker` and the
    /// record is, or must be, from after that. `revoked_first_ms`: when the CA first certified the key it ends.
    pub(crate) fn upholds(&self, revoker: &[u8; 32], stamp: u64, revoked_first_ms: u64) -> bool {
        self.0.get(revoker).is_none_or(|end| stamp <= end.cut_off && mycelium_core::hlc::pack(revoked_first_ms, 0) <= stamp)
    }
}

impl CaEnded {
    pub(crate) fn of(&self, node: &NodeId) -> Ends {
        let mut out: HashMap<[u8; 32], KeyEnd> = HashMap::new();
        for r in self.by_node.pin().get(node).into_iter().flatten() {
            out.entry(r.revocation.revoked_key).and_modify(|e| *e = e.and(r.end())).or_insert(r.end());
        }
        Ends(out)
    }

    /// Those records, in one order everywhere.
    pub(crate) fn records(&self, node: &NodeId) -> Vec<SignedCaRevocation> {
        let mut all = self.by_node.pin().get(node).cloned().unwrap_or_default();
        all.sort_by_cached_key(SignedCaRevocation::path);
        all
    }

    pub(crate) fn nodes(&self) -> Vec<NodeId> {
        self.by_node.pin().keys().cloned().collect()
    }

    /// Count `r`; whether it is new here. Its signature has been checked, now or before it was journaled.
    pub(crate) fn add(&self, r: &SignedCaRevocation) -> bool {
        let mut new = false;
        self.by_node.pin().compute(r.revocation.node_id.clone(), |held| {
            let held = held.map(|(_, v)| v.as_slice()).unwrap_or_default();
            new = !held.contains(r);
            if new { papaya::Operation::Insert([held, std::slice::from_ref(r)].concat()) } else { papaya::Operation::Abort(()) }
        });
        new
    }
}

/// Count the store's records for `node` that a CA this node trusts signed; how the CA ended the node's keys.
pub(crate) fn take_up(ctx: &TaskCtx, tls: &NodeTls, node: &NodeId) -> Ends {
    let ledger = &ctx.identity_ledger;
    let (held, mut fresh) = (&ledger.ca_ended, 0usize);
    let known = held.records(node);
    for (path, bytes) in crate::store::scan_kv_prefix(&ctx.kv_state, &format!("{CA_REVOCATION_PREFIX}{node}/")) {
        if known.iter().any(|r| r.path() == *path) {
            continue;
        }
        let digest = sha256(&[path.as_bytes(), &[0], &bytes].concat());
        if held.refused.pin().get(&digest) == Some(&tls.roots_generation()) {
            continue;
        }
        fresh += 1;
        if fresh > FRESH_PER_PASS {
            ledger.over_cap.fetch_add(1, Ordering::Relaxed);
            continue;
        }
        let read = SignedCaRevocation::decode(&bytes).ok().filter(|r| r.revocation.node_id == *node && r.path() == *path);
        let (generation, signed) = read.as_ref().map_or((tls.roots_generation(), false), |r| tls.verify_ca_revocation(r));
        match read.filter(|_| signed) {
            Some(r) => count(ctx, tls, &r),
            None => {
                let refused = held.refused.pin();
                if refused.len() >= JUDGED_MAX {
                    refused.clear();
                }
                refused.insert(digest, generation);
            }
        }
    }
    held.of(node)
}

fn count(ctx: &TaskCtx, tls: &NodeTls, signed: &SignedCaRevocation) {
    if !ctx.identity_ledger.ca_ended.add(signed) {
        return;
    }
    ctx.identity_ledger.journal_ca_record(signed.encode());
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
/// it, and the others then find it.
pub(crate) fn republish(ctx: &TaskCtx) -> usize {
    let held = &ctx.identity_ledger.ca_ended;
    let mut n = 0;
    for r in held.nodes().iter().flat_map(|node| held.records(node)) {
        n += usize::from(write(ctx, &r));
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
    super::revocation::refresh_through(ctx);
    Ok(r)
}
