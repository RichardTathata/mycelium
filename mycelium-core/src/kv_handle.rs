//! KV store operations — [`KvHandle`].
//!
//! Wraps the gossip KV layer (Layer I): last-write-wins state propagation,
//! prefix subscriptions, and the append-only log overlay.
//!
//! Obtain a handle via `GossipAgent::kv`. The quorum-durability overlay
//! (`set_with_min_acks`) is a Layer-III-flavoured *extension* and lives in the
//! full `mycelium` crate as `KvQuorumExt`, not here — "consistency as a service,
//! not a foundation".

use crate::context::CoreCtx;
use crate::ops::{kv_delete, kv_delete_async, kv_get, kv_scan_prefix, kv_set, kv_set_async};
use crate::store::PrefixPredicateWatcher;
use bytes::Bytes;
use std::{
    sync::{atomic::Ordering, Arc},
    time::{Duration, SystemTime, UNIX_EPOCH},
};
use tokio::sync::{mpsc, watch};

// ── Public types ──────────────────────────────────────────────────────────────

/// A single entry in an ordered durable log stream.
#[derive(Debug, Clone)]
pub struct LogEntry {
    /// HLC timestamp — a bound for [`KvHandle::scan_log`] and an inclusive floor for
    /// [`KvHandle::subscribe_log`] (not a resume token: entries can share a stamp, and a live
    /// subscription can deliver a lower stamp after a higher one).
    pub hlc:   u64,
    pub value: Bytes,
}

// ── Handle ────────────────────────────────────────────────────────────────────

/// Typed handle for KV store operations (Layer I).
///
/// Obtained via `GossipAgent::kv`.
/// Zero-cost: wraps a single `Arc<CoreCtx>` clone.
///
/// `KvHandle` is `Clone + Send + Sync` and can be stored, moved across tasks,
/// and shared between threads without any additional synchronisation.
#[derive(Clone)]
pub struct KvHandle {
    pub(crate) ctx: Arc<CoreCtx>,
}

impl KvHandle {
    /// Builds a handle directly from the substrate context. Used by the full
    /// `mycelium` crate's `GossipAgent::kv()` accessor.
    #[doc(hidden)]
    pub fn from_core(ctx: Arc<CoreCtx>) -> Self {
        Self { ctx }
    }

    /// The underlying substrate context. Lets the full crate's `KvQuorumExt`
    /// build the quorum-durability overlay off a core handle.
    #[doc(hidden)]
    pub fn core(&self) -> &Arc<CoreCtx> {
        &self.ctx
    }

    // ── Basic KV ─────────────────────────────────────────────────────────────

    /// Stores `value` under `key` locally and queues it for gossip to peers.
    ///
    /// Returns `true` if the update was queued for gossip. Returns `false` if the
    /// gossip channel was full or the shard has died (the local store is still
    /// updated in those cases — anti-entropy propagates the entry later), **or** if
    /// `key.len() + value.len()` exceeds
    /// [`MAX_KV_WRITE_BYTES`](crate::framing::MAX_KV_WRITE_BYTES), in which case the
    /// write is rejected outright (nothing applied anywhere, a `warn!` is logged):
    /// an entry that large cannot be encoded into a gossip frame and would silently
    /// never propagate. Use the bulk transport for payloads that large.
    #[must_use]
    #[tracing::instrument(level = "trace", skip(self, key, value), fields(node = %self.ctx.node_id))]
    pub fn set<K: Into<Arc<str>>>(&self, key: K, value: impl Into<Bytes>) -> bool {
        kv_set(&self.ctx, key.into(), value.into())
    }

    /// Returns the current value for `key`, or `None` if absent or tombstoned.
    #[tracing::instrument(level = "trace", skip(self), fields(node = %self.ctx.node_id, key))]
    pub fn get(&self, key: &str) -> Option<Bytes> {
        kv_get(&self.ctx, key)
    }

    /// Removes `key` locally and queues a tombstone for gossip to peers.
    ///
    /// Returns `true` if the tombstone was queued; `false` if the channel was
    /// full or the shard has died — the tombstone was applied locally but will
    /// not propagate to peers.
    #[must_use]
    pub fn delete<K: Into<Arc<str>>>(&self, key: K) -> bool {
        kv_delete(&self.ctx, key.into())
    }

    /// Like [`set`](Self::set), but awaits channel capacity instead of dropping
    /// the frame when the shard channel is full.
    #[must_use]
    #[tracing::instrument(level = "trace", skip(self, key, value), fields(node = %self.ctx.node_id))]
    pub async fn set_async<K: Into<Arc<str>>>(&self, key: K, value: impl Into<Bytes>) -> bool {
        kv_set_async(&self.ctx, key.into(), value.into()).await
    }

    /// Write `value` under `key` and return **what the write established** — the contracts axis'
    /// receipt path (item 1 PR 2; record `docs/design/contracts-receipts.md`).
    ///
    /// Where [`set`](Self::set) answers `bool` (was it queued for gossip?), this answers a
    /// [`WriteReceipt`](crate::receipt::WriteReceipt): the **local-application** rung (`Applied`, or `Superseded` when a newer
    /// value already held the key) and the **local-sync** rung (`OnDisk` only when this node
    /// actually synced it; `Buffered` under `SyncMode::Async`/`Os`; `Failed` when durability was
    /// not established — which is *not* the same as "the record is absent"; `NotConfigured` when
    /// nothing was promised). It claims no rung above: nothing here says a peer holds the write.
    ///
    /// `op` is the caller's [`OperationId`](crate::receipt::OperationId) — stable across retries, so a retry is recognisable.
    /// Retry through [`retry_with_receipt`](Self::retry_with_receipt), never by calling this
    /// again: that would tick a fresh HLC and re-rank the same operation under LWW.
    ///
    /// # Errors
    /// [`ReceiptError::Rejected`](crate::receipt::ReceiptError::Rejected) when the write is refused before anything is applied (an
    /// oversized key + value); [`ReceiptError::StoreFull`](crate::receipt::ReceiptError::StoreFull) when this node's store refused it at its
    /// live-entry cap — nothing applied, appended or gossiped (engineering review ER43).
    pub async fn set_with_receipt<K: Into<Arc<str>>>(
        &self,
        op: &crate::receipt::OperationId,
        key: K,
        value: impl Into<Bytes>,
    ) -> Result<crate::receipt::WriteReceipt, crate::receipt::ReceiptError> {
        let attempt = crate::receipt::AttemptId::fresh(op);
        self.set_with_receipt_as(op, &attempt, key, value).await
    }

    /// [`set_with_receipt`](Self::set_with_receipt) with a **caller-minted** attempt identity, for
    /// a caller that numbers its own deliveries (and can guarantee it does not reuse a number).
    pub async fn set_with_receipt_as<K: Into<Arc<str>>>(
        &self,
        op: &crate::receipt::OperationId,
        attempt: &crate::receipt::AttemptId,
        key: K,
        value: impl Into<Bytes>,
    ) -> Result<crate::receipt::WriteReceipt, crate::receipt::ReceiptError> {
        crate::ops::kv_set_with_receipt(
            &self.ctx,
            op.clone(),
            attempt.clone(),
            key.into(),
            value.into(),
            None,
        )
        .await
    }

    /// **Stamp an operation before dispatching it**, so it can be retried safely even if the
    /// receipt — or the whole process — is lost (contracts axis item 1 PR 3).
    ///
    /// The returned [`PreparedWrite`](crate::receipt::PreparedWrite) carries the operation's identity, its target, a binding of
    /// its content, and the HLC that **every** attempt will reuse. Commit it with
    /// [`commit_prepared`](Self::commit_prepared) or
    /// [`commit_prepared_requiring_sync`](Self::commit_prepared_requiring_sync), as often as
    /// needed: a late retry loses LWW and reports `Superseded` rather than clobbering a newer value.
    ///
    /// Re-issuing [`set_with_receipt`](Self::set_with_receipt) with the same `OperationId` does
    /// **not** achieve this — it mints a fresh HLC, and a retry arriving after something newer took
    /// the key would outrank it. Persist this token if the caller must survive its own restart; it
    /// is small, self-contained and serialisable, and it needs nothing remembered by any node.
    pub fn prepare_write<K: Into<Arc<str>>>(
        &self,
        op: &crate::receipt::OperationId,
        key: K,
        value: &[u8],
    ) -> crate::receipt::PreparedWrite {
        let key: Arc<str> = key.into();
        crate::receipt::PreparedWrite::new(
            op.clone(),
            Arc::clone(&key),
            crate::receipt::content_hash(&key, value, false),
            self.ctx.hlc.tick(),
        )
    }

    /// Commit a [`prepare_write`](Self::prepare_write) token. Idempotent by construction: every
    /// attempt carries the operation's original stamp, so re-committing after a lost acknowledgement
    /// is `AlreadyCurrent` if nothing moved, and `Superseded` if something newer took the key —
    /// never a silent overwrite of the newer value.
    ///
    /// # Errors
    /// [`ReceiptError::Conflict`](crate::receipt::ReceiptError::Conflict) if `value` is not the content the token was prepared for;
    /// [`ReceiptError::StoreFull`](crate::receipt::ReceiptError::StoreFull) as for [`set_with_receipt`](Self::set_with_receipt).
    pub async fn commit_prepared(
        &self,
        prepared: &crate::receipt::PreparedWrite,
        value: impl Into<Bytes>,
    ) -> Result<crate::receipt::WriteReceipt, crate::receipt::ReceiptError> {
        let (key, value) = self.check_prepared(prepared, value)?;
        crate::ops::kv_set_with_receipt(
            &self.ctx,
            prepared.operation_id.clone(),
            crate::receipt::AttemptId::fresh(&prepared.operation_id),
            key,
            value,
            Some(prepared.stamp),
        )
        .await
    }

    /// [`commit_prepared`](Self::commit_prepared) on the strong path: durable first, or nothing
    /// applied by this attempt. See [`set_requiring_sync`](Self::set_requiring_sync).
    pub async fn commit_prepared_requiring_sync(
        &self,
        prepared: &crate::receipt::PreparedWrite,
        value: impl Into<Bytes>,
    ) -> Result<crate::receipt::WriteReceipt, crate::receipt::ReceiptError> {
        let (key, value) = self.check_prepared(prepared, value)?;
        crate::ops::kv_set_requiring_sync(
            &self.ctx,
            prepared.operation_id.clone(),
            crate::receipt::AttemptId::fresh(&prepared.operation_id),
            key,
            value,
            Some(prepared.stamp),
        )
        .await
    }

    /// The content binding a prepared write carries: committing different bytes under the same
    /// operation identity is a conflict, not a second version of it.
    fn check_prepared(
        &self,
        prepared: &crate::receipt::PreparedWrite,
        value: impl Into<Bytes>,
    ) -> Result<(Arc<str>, Bytes), crate::receipt::ReceiptError> {
        let value: Bytes = value.into();
        let hash = crate::receipt::content_hash(&prepared.key, &value, false);
        if hash != prepared.content_hash {
            return Err(crate::receipt::ReceiptError::Conflict {
                operation_id: prepared.operation_id.clone(),
                expected: prepared.content_hash,
                found: hash,
            });
        }
        Ok((Arc::clone(&prepared.key), value))
    }

    /// Write `value` under `key` **only if this node can make it durable first** — the strong
    /// path (contracts axis item 1 PR 3).
    ///
    /// Where [`set_with_receipt`](Self::set_with_receipt) reports whatever durability the node's
    /// `SyncMode` happened to establish (`OnDisk`, or `Buffered` under `Async`/`Os`), this one
    /// *requires* `OnDisk`: it forces an `fdatasync` regardless of the mode, and **applies nothing
    /// until that returns**. The receipt's `local_durability` is therefore always
    /// [`LocalDurability::OnDisk`](crate::receipt::LocalDurability::OnDisk).
    ///
    /// The ordering is what makes the failure meaningful. Every other write applies first, so a
    /// durability failure leaves a value that readers, subscribers and peers may already have seen.
    /// Here, an error means **nothing became visible at this node** — until a restart: the record's
    /// frame may still be whole on disk (a failed sync, or a later record's write torn in the same
    /// group-committed batch) and replay after a restart (`ops::kv_set_requiring_sync`'s doc).
    ///
    /// # Errors
    /// [`ReceiptError::DurabilityNotEstablished`](crate::receipt::ReceiptError::DurabilityNotEstablished) when this node has no persistence configured, or
    /// when the forced write or sync failed — in both cases nothing was applied.
    /// [`ReceiptError::Rejected`](crate::receipt::ReceiptError::Rejected) for an oversized key + value. [`ReceiptError::StoreFull`](crate::receipt::ReceiptError::StoreFull) when the
    /// store's live-entry cap would refuse it — checked before the WAL is touched (ER43).
    pub async fn set_requiring_sync<K: Into<Arc<str>>>(
        &self,
        op: &crate::receipt::OperationId,
        key: K,
        value: impl Into<Bytes>,
    ) -> Result<crate::receipt::WriteReceipt, crate::receipt::ReceiptError> {
        let attempt = crate::receipt::AttemptId::fresh(op);
        crate::ops::kv_set_requiring_sync(
            &self.ctx,
            op.clone(),
            attempt,
            key.into(),
            value.into(),
            None,
        )
        .await
    }

    /// [`set_requiring_sync`](Self::set_requiring_sync) as a retry of `prior`: the operation's
    /// original stamp is reused and same-identity-different-content is refused, exactly as in
    /// [`retry_with_receipt`](Self::retry_with_receipt).
    pub async fn retry_requiring_sync<K: Into<Arc<str>>>(
        &self,
        prior: &crate::receipt::WriteReceipt,
        key: K,
        value: impl Into<Bytes>,
    ) -> Result<crate::receipt::WriteReceipt, crate::receipt::ReceiptError> {
        use crate::receipt::{content_hash, AttemptId, ReceiptError};
        let key: Arc<str> = key.into();
        let value: Bytes = value.into();
        let hash = content_hash(&key, &value, false);
        if key != prior.key || hash != prior.content_hash {
            return Err(ReceiptError::Conflict {
                operation_id: prior.operation_id.clone(),
                expected: prior.content_hash,
                found: hash,
            });
        }
        crate::ops::kv_set_requiring_sync(
            &self.ctx,
            prior.operation_id.clone(),
            AttemptId::fresh(&prior.operation_id),
            key,
            value,
            Some(prior.stamp),
        )
        .await
    }

    /// Re-submit the operation `prior` receipted, as a further attempt.
    ///
    /// Two contract rules live here (item 1, D11):
    ///
    /// 1. **A retry reuses the original stamp.** The update carries `prior.stamp`, not a fresh HLC
    ///    tick, so the same logical operation ranks identically under LWW however many times it is
    ///    attempted. Without this a late retry could overwrite a newer value that had legitimately
    ///    superseded it.
    /// 2. **Same identity, different content is a [`ReceiptError::Conflict`](crate::receipt::ReceiptError::Conflict)** — nothing is
    ///    written. An identity that meant two things would make every receipt about it ambiguous.
    ///
    /// The returned receipt carries a **fresh** [`AttemptId`](crate::receipt::AttemptId), so every delivery is
    /// distinguishable — including two retries from the same prior receipt, which happens when a
    /// retry's response is lost or when replacement workers share the last receipt they saw. Use
    /// [`retry_with_receipt_as`](Self::retry_with_receipt_as) to mint the identity yourself.
    pub async fn retry_with_receipt<K: Into<Arc<str>>>(
        &self,
        prior: &crate::receipt::WriteReceipt,
        key: K,
        value: impl Into<Bytes>,
    ) -> Result<crate::receipt::WriteReceipt, crate::receipt::ReceiptError> {
        let attempt = crate::receipt::AttemptId::fresh(&prior.operation_id);
        self.retry_with_receipt_as(prior, &attempt, key, value).await
    }

    /// [`retry_with_receipt`](Self::retry_with_receipt) with a **caller-minted** attempt identity.
    pub async fn retry_with_receipt_as<K: Into<Arc<str>>>(
        &self,
        prior: &crate::receipt::WriteReceipt,
        attempt: &crate::receipt::AttemptId,
        key: K,
        value: impl Into<Bytes>,
    ) -> Result<crate::receipt::WriteReceipt, crate::receipt::ReceiptError> {
        use crate::receipt::{content_hash, ReceiptError};
        let key: Arc<str> = key.into();
        let value: Bytes = value.into();
        let hash = content_hash(&key, &value, false);
        if key != prior.key || hash != prior.content_hash {
            return Err(ReceiptError::Conflict {
                operation_id: prior.operation_id.clone(),
                expected: prior.content_hash,
                found: hash,
            });
        }
        crate::ops::kv_set_with_receipt(
            &self.ctx,
            prior.operation_id.clone(),
            attempt.clone(),
            key,
            value,
            Some(prior.stamp),
        )
        .await
    }

    /// Like [`delete`](Self::delete), but awaits channel capacity instead of
    /// dropping the frame when the shard channel is full.
    #[must_use]
    pub async fn delete_async<K: Into<Arc<str>>>(&self, key: K) -> bool {
        kv_delete_async(&self.ctx, key.into()).await
    }

    // The quorum-durability overlay `set_with_min_acks` is an upper-crate
    // extension (`mycelium::KvQuorumExt`): durability-by-ACK-count is a guarantee
    // layered *on* the substrate, not part of it. See src/agent/kv_quorum_ext.rs.

    // ── Scan / list ───────────────────────────────────────────────────────────

    /// Returns a snapshot of all keys that have a live (non-tombstone) value.
    pub fn keys(&self) -> Vec<Arc<str>> {
        let guard = self.ctx.kv_state.store.pin();
        guard.iter()
            .filter(|(_, v)| v.data.is_some())
            .map(|(k, _)| Arc::clone(k))
            .collect()
    }

    /// Returns all live key-value pairs whose key starts with `prefix`.
    #[tracing::instrument(level = "trace", skip(self), fields(node = %self.ctx.node_id, prefix))]
    pub fn scan_prefix(&self, prefix: &str) -> Vec<(Arc<str>, Bytes)> {
        kv_scan_prefix(&self.ctx, prefix)
    }

    // ── Subscriptions ─────────────────────────────────────────────────────────

    /// Subscribes to changes under a key `prefix`.
    ///
    /// Returns a `watch::Receiver<u64>` whose value increments every time a key
    /// matching the prefix is written or tombstoned. Closed senders are evicted
    /// on the next matching write.
    #[must_use]
    pub fn subscribe_prefix<P: Into<Arc<str>>>(&self, prefix: P) -> watch::Receiver<u64> {
        crate::store::subscribe_prefix_watch(&self.ctx.kv_state, prefix.into())
    }

    /// Like [`subscribe_prefix`](Self::subscribe_prefix) but only notifies when
    /// the written key satisfies `predicate`. Cuts wake-up amplification when only
    /// a subset of keys under the prefix is relevant.
    #[must_use]
    pub fn subscribe_prefix_with_predicate<P, F>(
        &self,
        prefix:    P,
        predicate: F,
    ) -> watch::Receiver<u64>
    where
        P: Into<Arc<str>>,
        F: Fn(&str) -> bool + Send + Sync + 'static,
    {
        let prefix_arc: Arc<str> = prefix.into();
        let (tx, rx)             = watch::channel(0u64);
        let entry = PrefixPredicateWatcher {
            prefix:    prefix_arc,
            predicate: Arc::new(predicate),
            tx:        Arc::new(tx),
        };
        let id = self.ctx.kv_state.next_pred_watcher_id.fetch_add(1, Ordering::Relaxed);
        self.ctx.kv_state.prefix_predicate_watchers.pin().insert(id, entry);
        rx
    }

    /// Subscribes to changes for `key`.
    ///
    /// The receiver's initial value is a snapshot of the store at subscription time.
    #[must_use]
    pub fn subscribe<K: Into<Arc<str>>>(&self, key: K) -> watch::Receiver<Option<Bytes>> {
        crate::store::subscribe_key_watch(&self.ctx.kv_state, key.into())
    }

    // ── Persistent quorum ─────────────────────────────────────────────────────

    /// Counts distinct senders of `kind` within `window` using Layer I as evidence.
    ///
    /// Unlike [`MeshHandle::quorum`](crate::MeshHandle::quorum), which reads the in-memory sender
    /// log, this reads `sys/quorum/{kind}/` from the KV store — durable across restarts.
    pub fn quorum_persistent(&self, kind: &str, window: Duration) -> usize {
        use crate::signal::kv_ns;
        // Asking about a kind makes this node keep its evidence for it (2.32, #602's re-review).
        self.ctx.signal_handlers.pin_kind_for(kind, window);
        let prefix   = format!("{}{}/", kv_ns::QUORUM, kind);
        let now_ms   = SystemTime::now()
            .duration_since(UNIX_EPOCH).unwrap_or_default()
            .as_millis() as u64;
        let window_ms = window.as_millis() as u64;
        kv_scan_prefix(&self.ctx, &prefix)
            .into_iter()
            .filter(|(_, v)| {
                v.get(..8)
                    .and_then(|b| b.try_into().ok())
                    .map(|b: [u8; 8]| u64::from_le_bytes(b))
                    .map(|ts| now_ms.saturating_sub(ts) <= window_ms)
                    .unwrap_or(false)
            })
            .count()
    }

    // ── Append-only log overlay ───────────────────────────────────────────────

    /// Appends `value` to `stream`. Writes `log/{stream}/{hlc:016x}` to the
    /// gossip KV. Returns the HLC timestamp of the written entry.
    pub fn append(&self, stream: &str, value: impl Into<Bytes>) -> u64 {
        let hlc = self.ctx.hlc.tick();
        // Salt the key with the node id. Two nodes appending in the same wall-ms both stamp
        // `pack(ms, 0)`; without the salt they collide on ONE key and LWW silently drops one
        // append (and the loss is anti-entropy-digest-invisible) — audit 2026-07-15. The HLC is
        // still the first key segment, so ordering + range scans are unchanged.
        let node = &self.ctx.node_id;
        let _ = kv_set(&self.ctx, Arc::from(format!("log/{stream}/{hlc:016x}/{node}").as_str()), value.into());
        hlc
    }

    /// Range scan of `stream`. Returns entries with HLC in `[from, to)`, sorted by HLC.
    ///
    /// `from = 0` means from the beginning; `to = u64::MAX` means to the end.
    pub fn scan_log(&self, stream: &str, from: u64, to: u64) -> Vec<LogEntry> {
        let prefix = format!("log/{stream}/");
        let mut rows: Vec<(u64, Arc<str>, Bytes)> = kv_scan_prefix(&self.ctx, &prefix)
            .into_iter()
            .filter_map(|(k, v)| {
                let suffix = k.strip_prefix(&prefix)?;
                // HLC is the first key segment; a `/{node}` salt may follow it (see `append`).
                let hlc = u64::from_str_radix(suffix.split('/').next()?, 16).ok()?;
                if hlc >= from && hlc < to { Some((hlc, Arc::from(k.as_ref()), v)) } else { None }
            })
            .collect();
        // Stable total order every node agrees on: (hlc, key). The key carries the node salt, so
        // two same-HLC appends from different nodes get a deterministic order (not scan order).
        rows.sort_by(|a, b| a.0.cmp(&b.0).then_with(|| a.1.cmp(&b.1)));
        rows.into_iter().map(|(hlc, _, value)| LogEntry { hlc, value }).collect()
    }

    /// Tombstones all entries in `stream` with HLC < `before_hlc`.
    pub fn compact_log(&self, stream: &str, before_hlc: u64) {
        let prefix = format!("log/{stream}/");
        for (k, _) in kv_scan_prefix(&self.ctx, &prefix) {
            let suffix = k.strip_prefix(&prefix).unwrap_or("");
            if let Some(hlc) = suffix.split('/').next().and_then(|s| u64::from_str_radix(s, 16).ok())
                && hlc < before_hlc {
                    let _ = kv_delete(&self.ctx, k);
                }
        }
    }

    /// Subscribes to live entries in `stream` at or after `since_hlc`.
    ///
    /// **Every live entry at or after `since_hlc` is delivered once per subscription.** The backlog, and each
    /// batch after it, is in `(hlc, key)` order, as [`scan_log`](Self::scan_log) sorts; an entry that reaches
    /// this node late — a peer's append at the same stamp, or one stamped *below* the last delivered, from a
    /// lagging writer or a healed partition — is delivered when it arrives, so across batches the order is
    /// **arrival order** and a stamp can be lower than the one before it. `since_hlc` is a floor, not a
    /// resume token: a resumed subscription opens at the highest stamp it handled, inclusive, and sees that
    /// stamp's entries again; an entry stamped below it is not delivered (a lossless resume scans the gap).
    /// The subscription keeps one key suffix per live entry at or after `since_hlc`
    /// ([`LiveCursor`](crate::log_cursor::LiveCursor)); [`compact_log`](Self::compact_log) shrinks it.
    ///
    /// A background task re-scans on every write under `log/{stream}/`. It ends when the returned receiver
    /// is dropped — at once, not at the next write — or when the node shuts down (engineering review ER8).
    pub fn subscribe_log(&self, stream: &str, since_hlc: u64) -> mpsc::Receiver<LogEntry> {
        let (tx, rx)     = mpsc::channel::<LogEntry>(256);
        let prefix       = Arc::from(format!("log/{stream}/").as_str());
        let stream_str   = stream.to_string();
        let handle       = self.clone();
        let mut watcher  = self.subscribe_prefix(Arc::clone(&prefix));
        let mut shutdown = self.ctx.shutdown_tx.subscribe();
        let mut cursor   = crate::log_cursor::LiveCursor::new(since_hlc);

        tokio::spawn(async move {
            loop {
                for row in cursor.pending(&handle.ctx.kv_state, &stream_str) {
                    let entry = LogEntry { hlc: row.hlc, value: row.value.clone() };
                    tokio::select! {
                        sent = tx.send(entry) => if sent.is_err() { return; },
                        _ = shutdown.wait_for(|v| *v) => return,
                    }
                    cursor.mark(&row);
                }
                tokio::select! {
                    _ = tx.closed() => return,
                    changed = watcher.changed() => if changed.is_err() { return; },
                    _ = shutdown.wait_for(|v| *v) => return,
                }
            }
        });

        rx
    }

    /// **Single-active** log-group subscription — the contract is *at most one consumer
    /// processes a stream at a time* (an exact-once ordered consumer with failover), **not**
    /// load-balanced work-sharing across the group. For competitive, load-balanced
    /// exactly-once *work distribution* (each item claimed by exactly one of many workers),
    /// use a work queue — the `mycelium-tuple-space` companion, which claims each item
    /// atomically. A single shared, advancing offset (this API) fundamentally cannot do
    /// competitive per-item consumption; that is a different pattern. See the
    /// `log-group vs work-queue` architecture note and issue #149.
    ///
    /// **Consistency here is best-effort.** This core path coordinates via an LWW claim, which
    /// is *not* mutually exclusive: under concurrent cross-node consumers it can briefly admit
    /// two active consumers, so an entry may be delivered more than once. For a *consensus*-backed
    /// single-active claim (true exact-once), use the gateway endpoint
    /// `GET /gateway/overlay/log/group/subscribe`. The group's position is the last entry's `(hlc, key)`
    /// ([`log_cursor`](crate::log_cursor)), recorded at `clog/{stream}/{group}/cursor` and, HLC only, at
    /// `clog/{stream}/{group}/offset`, **after** the entry enters the receiver's channel (capacity 64):
    /// entries queued when the receiver is dropped are lost to this group.
    ///
    /// The background task ends when the receiver is dropped or the node shuts down: its send and its idle wait
    /// are raced against the shutdown signal, polled first, as [`subscribe_log`](Self::subscribe_log)'s are (ER8).
    pub async fn subscribe_log_group(
        &self,
        stream: &str,
        group:  &str,
    ) -> mpsc::Receiver<LogEntry> {
        let (tx, rx)     = mpsc::channel::<LogEntry>(64);
        let stream       = stream.to_string();
        let group        = group.to_string();
        let handle       = self.clone();
        let mut shutdown = self.ctx.shutdown_tx.subscribe();

        tokio::spawn(async move {
            loop {
                // No claim, and no position, after shutdown.
                if *shutdown.borrow() { return; }
                // Best-effort claim: LWW write acts as a soft lock.
                let lock_name   = format!("clog/{stream}/{group}/claim");
                let lock_key    = Arc::from(format!("lock/{lock_name}").as_str());
                let now_ms      = SystemTime::now()
                    .duration_since(UNIX_EPOCH)
                    .map(|d| d.as_millis() as u64)
                    .unwrap_or(0);
                let lock_json   = serde_json::json!({
                    "holder":     handle.ctx.node_id.to_string(),
                    "expires_ms": now_ms + 30_000u64,
                });
                let lock_value  = Bytes::from(
                    serde_json::to_vec(&lock_json).unwrap_or_default()
                );
                let _           = kv_set(&handle.ctx, lock_key, lock_value);

                // The group's position, `(hlc, key)` — the order `scan_log` sorts by. An HLC-only
                // offset (`offset + 1`) skipped an entry sharing its HLC with the last one handed on
                // (post-360 row E; `crate::log_cursor`). Comparisons only: a hostile offset of
                // `u64::MAX` reads as "everything consumed", never an overflow (audit 2026-07-15).
                let position = crate::log_cursor::read_position(&handle.ctx.kv_state, &stream, &group);
                let next = crate::log_cursor::rows_after(&handle.ctx.kv_state, &stream, &position)
                    .into_iter()
                    .next();

                if let Some(row) = next {
                    // Handed on first, recorded after (post-360 row E): an entry sent to a receiver
                    // that is gone is not consumed.
                    // A send parked on a full receiver ends at shutdown, the entry not recorded.
                    let entry = LogEntry { hlc: row.hlc, value: row.value.clone() };
                    tokio::select! { biased;
                        _ = shutdown.wait_for(|v| *v) => return,
                        sent = tx.send(entry) => if sent.is_err() { return; },
                    }
                    crate::log_cursor::record(&handle.ctx, &stream, &group, &row);
                } else {
                    // Idle: a dropped receiver is otherwise noticed only by a failed send.
                    tokio::select! { biased;
                        _ = shutdown.wait_for(|v| *v) => return,
                        _ = tx.closed() => return,
                        _ = tokio::time::sleep(Duration::from_millis(100)) => {}
                    }
                }
            }
        });

        rx
    }
}
