//! [`GossipAgent::set_with_replica_sync`](crate::GossipAgent::set_with_replica_sync) — a write that asks the peers
//! whether they hold it on disk. Durability, not consensus: see the method docs.

use bytes::Bytes;
use std::{sync::Arc, time::Duration};

// ── The persisted-by-peer receipt (item 1 PR 4b) ────────────────────────────────────────────────

impl crate::GossipAgent {
    /// Writes `value` under `key`, then **asks every peer** whether it holds that exact operation
    /// on disk, and returns a receipt naming who answered.
    ///
    /// It asks because watching the gossip stream for evidence of its own write cannot work: an
    /// update's `sender` is its originating node across every hop, fan-out excludes the origin, and
    /// anti-entropy re-attributes what it delivers to the receiver
    /// (`docs/design/contracts-receipts.md` §1a).
    ///
    /// It lives on the agent rather than on [`KvHandle`](mycelium_core::KvHandle) because the
    /// question is a cross-node protocol and the core handle has no way to send one — core knows
    /// nothing about RPC, deliberately ("consistency as a service, not a foundation").
    ///
    /// # What the receipt establishes
    ///
    /// [`ReplicaSync::persisted_by`](mycelium_core::receipt::ReplicaSync::persisted_by) names peers
    /// that answered **persisted**: at the moment of answering, that peer's store held this key at
    /// this exact HLC stamp with this exact content, and its WAL `fdatasync` returned `Ok` — so it
    /// holds the record across its own crash and restart, because replay restores it.
    ///
    /// [`missing`](mycelium_core::receipt::ReplicaSync::missing) names everyone else, and means
    /// **unknown — not "did not persist"**. A peer that is unreachable, mid-restart, running a
    /// build without the handler, or holding a newer value for this key all land there. None of
    /// those establishes absence, and a timeout is never a negative on this axis.
    ///
    /// **Read [`application`](crate::WriteReceipt::application) before the peers.** Where it is `Superseded` a newer value stood at the key already: a peer
    /// that has not heard of it can hold this write, and it is not the one that is read.
    ///
    /// The origin is never queried and never counted. Nothing here claims a **destination commit**:
    /// no external system has been told anything.
    ///
    /// # How long it takes
    ///
    /// It returns when every peer on this node's list has answered **persisted**, or at `timeout`. One that has just died, or
    /// has no `[persistence]`, does not, and then the call takes the whole `timeout`, however many have answered: choose one
    /// the caller can wait each time.
    ///
    /// # Errors
    ///
    /// Only the local write can fail — [`ReceiptError`](crate::ReceiptError) as for any receipt-returning write. The
    /// peer query never fails the call: peers that do not answer are reported as unknown, which is
    /// the honest outcome and the reason this returns a receipt rather than a count.
    pub async fn set_with_replica_sync(
        &self,
        key:     impl Into<Arc<str>>,
        value:   impl Into<Bytes>,
        timeout: Duration,
    ) -> Result<mycelium_core::receipt::WriteReceipt, mycelium_core::receipt::ReceiptError> {
        use mycelium_core::ops::kv_set_with_receipt;
        use mycelium_core::receipt::{AttemptId, OperationId};

        let key:   Arc<str> = key.into();
        let value: Bytes    = value.into();
        let ctx = Arc::clone(&self.service().ctx);

        // One operation identity for the write and the question, so the peers are asked about
        // exactly what was written and nothing has to be re-derived.
        let op = OperationId::generate(self.node_id());
        let attempt = AttemptId::fresh(&op);
        let mut receipt =
            kv_set_with_receipt(&ctx, op, attempt, Arc::clone(&key), value, None).await?;

        receipt.replica_sync = super::replica_sync::collect(
            &ctx,
            super::replica_sync::Query {
                stamp: receipt.stamp,
                content_hash: receipt.content_hash,
                key: Arc::clone(&key),
            },
            timeout,
        )
        .await;
        Ok(receipt)
    }
}
