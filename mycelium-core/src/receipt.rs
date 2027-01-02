//! Receipts — what an acknowledgement proves, by rung (v3 contracts axis item 1, PR 2).
//!
//! The record is [`docs/design/contracts-receipts.md`](../../../docs/design/contracts-receipts.md);
//! this module is its vocabulary in code. Four receipts, never conflated and never inferred from
//! one another:
//!
//! | Receipt | Establishes | This PR |
//! |---|---|---|
//! | **local application** | the operation was applied to this node's store, or superseded under LWW | [`LocalApplication`], returned |
//! | **local sync** | *this exact operation* crossed this node's persistence barrier | [`LocalDurability`], returned |
//! | **replica sync** | named, distinct peers persisted *this exact operation* | [`ReplicaSync`] — the vocabulary; PR 4a/4b establish it |
//! | **destination commit** | a destination committed the business change and its dedup result in one transaction | [`DestinationCommit`] — the vocabulary; PR 5 establishes it |
//!
//! **A receipt names its rung and nothing above it.** `Applied` is not `OnDisk`; `OnDisk` on one
//! node is not replica sync; three replicas are not a destination commit. Nothing here infers a
//! higher rung from a lower one.
//!
//! **Identity.** Every operation carries a caller-minted [`OperationId`], stable across retries and
//! worker replacement, and each delivery attempt an [`AttemptId`]. These are *the* identities —
//! the AE action envelope binds them and the `GatewayCaller` context attributes them; nothing else
//! mints a second scheme.
//!
//! **A timeout is not a negative.** Where an operation's fate is unknown the answer is
//! [`ReceiptError::DeliveryUnknown`], carrying the rungs that *were* established. No verb here
//! returns "nothing happened", because no verb here can know that.

use crate::node_id::NodeId;
use std::sync::Arc;

// ── Identities ───────────────────────────────────────────────────────────────

/// A caller-minted identity for a logical operation, assigned **before dispatch** and **stable
/// across retries**, worker replacement and gateway hops. The key of every receipt, and of
/// destination-side dedup.
///
/// It is a *correlation* identity, never authority: a client may supply one (that is the point —
/// its retries must be recognisable), while who the caller *is* comes only from the verified
/// caller context.
#[derive(Clone, Debug, PartialEq, Eq, Hash, PartialOrd, Ord, serde::Serialize, serde::Deserialize)]
pub struct OperationId(Arc<str>);

impl OperationId {
    /// Adopt a caller-supplied identity.
    pub fn new(id: impl Into<Arc<str>>) -> Self {
        Self(id.into())
    }

    /// Mint one for a caller that has none: `{node}/{random}`. Unique, but **not** stable across
    /// processes — a caller whose retries must be recognised supplies its own.
    pub fn generate(node: &NodeId) -> Self {
        Self(Arc::from(format!("{node}/{:016x}", fastrand::u64(..)).as_str()))
    }

    /// The identity as a string.
    pub fn as_str(&self) -> &str {
        &self.0
    }
}

impl std::fmt::Display for OperationId {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str(&self.0)
    }
}

/// One delivery attempt of an [`OperationId`] — what distinguishes "the second try was acked" from
/// "the first was".
#[derive(Clone, Debug, PartialEq, Eq, Hash, PartialOrd, Ord)]
pub struct AttemptId(Arc<str>);

impl AttemptId {
    /// A **fresh identity for one dispatch**: `{operation}#{16 random hex}`.
    ///
    /// Each delivery gets its own, because two deliveries can otherwise collide: retrying twice
    /// from the same prior receipt — which happens naturally when a retry's response is lost, or
    /// when replacement workers share the last receipt they saw — would derive the same number
    /// twice and make two distinct deliveries indistinguishable (review, 2026-09-15). A caller that
    /// wants deterministic numbering mints its own with [`of`](Self::of) and passes it to the
    /// `*_as` verbs.
    pub fn fresh(op: &OperationId) -> Self {
        Self(Arc::from(format!("{op}#{:016x}", fastrand::u64(..)).as_str()))
    }

    /// The `n`-th attempt of `op`, rendered `{operation}#{n}` — for a caller that numbers its own
    /// attempts and can guarantee it does not reuse a number.
    pub fn of(op: &OperationId, n: u32) -> Self {
        Self(Arc::from(format!("{op}#{n}").as_str()))
    }

    /// The attempt as a string.
    pub fn as_str(&self) -> &str {
        &self.0
    }
}

impl std::fmt::Display for AttemptId {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str(&self.0)
    }
}

// ── Prepared operations ──────────────────────────────────────────────────────

/// An operation **stamped before dispatch** — identity, target, content binding and HLC — so the
/// caller can retry it safely without needing the node, or its own earlier receipt, to remember
/// anything.
///
/// This is what makes a retry safe after a **lost acknowledgement**. Re-issuing an ordinary write
/// with the same [`OperationId`] mints a *fresh* HLC, so a retry that arrives after something newer
/// took the key would outrank and silently undo it — the hazard D11 exists to prevent. Committing
/// the same `PreparedWrite` again re-submits the original stamp, so a late retry loses LWW and is
/// reported [`LocalApplication::Superseded`] instead (review of PR 3, 2026-09-15).
///
/// It is `Serialize`/`Deserialize` on purpose: a caller that must survive **its own** restart —
/// the case where a receipt is lost — persists this token beside whatever made it decide to write.
/// Small and self-contained: no node state, nothing to expire, nothing to evict.
///
/// A prepared write binds its content. Committing it with different bytes is a
/// [`ReceiptError::Conflict`]; genuinely different content is a different operation and needs its
/// own token.
#[derive(Clone, Debug, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
pub struct PreparedWrite {
    /// The logical operation.
    pub operation_id: OperationId,
    /// The key this operation writes.
    pub key: Arc<str>,
    /// The content binding, from [`content_hash`].
    pub content_hash: u64,
    /// The HLC allocated at preparation — reused by **every** attempt.
    pub stamp: u64,
}

impl PreparedWrite {
    /// Build a prepared write directly (the usual route is
    /// [`KvHandle::prepare_write`](crate::kv_handle::KvHandle::prepare_write), which allocates the
    /// stamp from the node's HLC).
    pub fn new(operation_id: OperationId, key: Arc<str>, content_hash: u64, stamp: u64) -> Self {
        Self { operation_id, key, content_hash, stamp }
    }
}

// ── Rung 1: local application ────────────────────────────────────────────────

/// What became of an operation at this node's store — the **local application** receipt.
///
/// Four outcomes, because the store's "nothing changed" covers three different truths and a
/// receipt that called them all `Superseded` would claim a newer value had won when none had
/// (found by review, 2026-09-15).
#[non_exhaustive]
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum LocalApplication {
    /// This operation's value is the one the store now holds, and this write is what put it there.
    Applied,
    /// The store already held **exactly this operation's value at its stamp** — an idempotent
    /// retry. Nothing changed because nothing needed to: the operation *is* current. Distinct from
    /// [`Superseded`](Self::Superseded), where a *different, newer* value won.
    AlreadyCurrent,
    /// A **newer** value already held the key, so LWW kept it. The operation is not lost or
    /// failed; a reader sees the newer value.
    Superseded,
    /// The store **refused** the write: the live-entry cap (`max_store_entries`) was reached. The
    /// key may be absent entirely — nothing newer won, and nothing was applied.
    Refused,
}

impl LocalApplication {
    /// Does the store now hold this operation's value — whether this write put it there or found
    /// it already current?
    pub fn is_current(&self) -> bool {
        matches!(self, LocalApplication::Applied | LocalApplication::AlreadyCurrent)
    }

    /// The outcome's stable name — what the gateway's KV receipts answer as `"application"`: `applied` ·
    /// `already_current` · `superseded` · `refused`. Pinned by a test, as [`LocalDurability::tag`] is: a rename here is
    /// a wire change for every SDK.
    pub fn tag(&self) -> &'static str {
        match self {
            LocalApplication::Applied => "applied",
            LocalApplication::AlreadyCurrent => "already_current",
            LocalApplication::Superseded => "superseded",
            LocalApplication::Refused => "refused",
        }
    }
}

// ── Rung 2: local sync ───────────────────────────────────────────────────────

/// Whether **this exact operation** crossed this node's persistence barrier — the **local sync**
/// receipt.
///
/// Read [`Failed`](Self::Failed) precisely: it means *durability was not established*, **not**
/// that the record is absent. The WAL writes the record before it syncs, so after a failure the
/// bytes may or may not be on disk and a later replay may restore them. Nothing is promised;
/// nothing is denied either. [`Unknown`](Self::Unknown) says less still: nobody has answered yet.
///
/// Serialisable because the AE slice records the rung an effect achieved **into the evidence
/// journal** — the join the composition finding asked for (`docs/design/composed-effect.md`). It is
/// carried there rather than restated as a string, because a second spelling of a durability rung
/// is a second vocabulary, and the one thing that record refuses to mint is a parallel ledger.
#[non_exhaustive]
#[derive(Clone, Debug, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum LocalDurability {
    /// The record was written **and synced**: a forced `fdatasync` returned, or the node's
    /// `SyncMode::Flush` syncs every append. The one state that establishes durability.
    OnDisk,
    /// The WAL accepted the record, but this node's [`SyncMode`](crate::config::SyncMode) does not
    /// force a sync per append (`Async`, `Os`), so the bytes sit in the OS page cache: they
    /// survive a process crash and are lost to a power failure until the next sync or snapshot.
    ///
    /// *This state was missing from the first draft of the contract record*, which assumed every
    /// write was either forced to disk or failed — true only under `Flush` or an explicit
    /// `append_sync`. A receipt that said `OnDisk` here would have claimed a durability the node
    /// never established (found while implementing PR 2, 2026-09-15). PR 3's required-sync write is
    /// how a caller demands `OnDisk` instead.
    Buffered,
    /// Durability was **not established**: the node is configured to persist and its log is not open
    /// (it was never started), the writer was gone, or the write or sync returned an error. Never read as "the record is absent".
    Failed(String),
    /// **Nobody knows yet**: the write stopped waiting for its log at the bound (`GossipConfig::wal_ack_timeout_ms`), and
    /// the log had not answered. The record may be on disk, may reach it later, or may never. Read it neither as
    /// durable nor as failed: ask again, or write again. The string says which wait ran out, and whether the record had
    /// been handed to the log.
    Unknown(String),
    /// No persistence is configured on this node, so nothing was promised and nothing is claimed.
    NotConfigured,
}

impl LocalDurability {
    /// Does this receipt establish that the operation is on disk? Only [`OnDisk`](Self::OnDisk)
    /// does — `Buffered` and `NotConfigured` promise nothing, `Failed` denies nothing, and `Unknown` says nothing.
    pub fn is_durable(&self) -> bool {
        matches!(self, LocalDurability::OnDisk)
    }

    /// The state's stable name — the **one vocabulary** the gateway JSON (`"local_durability"`)
    /// and the SDKs share (item 1 PR 7): `on_disk` · `buffered` · `not_configured` · `failed` ·
    /// `unknown`.
    /// Pinned by a test, because a rename here is a wire change for every SDK.
    pub fn tag(&self) -> &'static str {
        match self {
            LocalDurability::OnDisk => "on_disk",
            LocalDurability::Buffered => "buffered",
            LocalDurability::Failed(_) => "failed",
            LocalDurability::Unknown(_) => "unknown",
            LocalDurability::NotConfigured => "not_configured",
        }
    }

    /// Why durability was not established — `Some` only for [`Failed`](Self::Failed), and so not for
    /// [`Unknown`](Self::Unknown), which is no failure.
    pub fn failure_reason(&self) -> Option<&str> {
        match self {
            LocalDurability::Failed(reason) => Some(reason),
            _ => None,
        }
    }

    /// The JSON field a gateway puts beside `"local_durability"` for a state that has something to explain:
    /// `local_durability_error` for [`Failed`](Self::Failed), `local_durability_detail` for [`Unknown`](Self::Unknown). Two
    /// names, so a reader that takes an `…_error` for a failure never takes an unknown for one.
    pub fn json_explanation(&self) -> Option<(&'static str, &str)> {
        match self {
            LocalDurability::Failed(why) => Some(("local_durability_error", why)),
            LocalDurability::Unknown(why) => Some(("local_durability_detail", why)),
            _ => None,
        }
    }

    /// What an append's `Err` establishes: [`Unknown`](Self::Unknown) if the wait for the log ran out
    /// ([`persistence::wait_ran_out`](crate::persistence::wait_ran_out)), [`Failed`](Self::Failed) for the log's own answer.
    pub fn from_append_error(e: &std::io::Error) -> Self {
        match crate::persistence::wait_ran_out(e) {
            Some(ran_out) => LocalDurability::Unknown(ran_out.to_string()),
            None => LocalDurability::Failed(e.to_string()),
        }
    }
}

// ── Rung 3: replica sync (vocabulary; established by PR 4a/4b) ───────────────

/// Which **named, distinct peers** persisted this exact operation — the **replica sync** receipt.
///
/// The origin is never counted. Filled by `GossipAgent::set_with_replica_sync` (item 1 PR 4b),
/// which **asks** each peer whether it holds the operation rather than watching the gossip stream
/// for evidence the substrate cannot carry (`docs/design/contracts-receipts.md` §1a).
///
/// A name in `persisted_by` means: at the moment that peer answered, its store held this key at
/// this exact HLC stamp with this exact content **and** its WAL `fdatasync` returned `Ok` — so it
/// holds the record across its own crash and restart. A name in [`missing`](Self::missing) means
/// **unknown**: unreachable, mid-restart, running a build without the handler, or now holding a
/// newer value. None of those establishes that the peer does not hold it.
#[non_exhaustive]
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct ReplicaSync {
    /// Peers that reported persisting **this exact operation**.
    pub persisted_by: Vec<NodeId>,
    /// Peers that were asked and did not report — *unknown*, not "did not persist".
    pub missing: Vec<NodeId>,
}

impl ReplicaSync {
    /// A replica-sync receipt naming who persisted and who did not answer.
    pub fn new(persisted_by: Vec<NodeId>, missing: Vec<NodeId>) -> Self {
        Self { persisted_by, missing }
    }
}

// ── Rung 4: destination commit (vocabulary; established by PR 5) ─────────────

/// Whether a destination's transaction was the first to carry this operation, or a replay of one
/// it had already committed.
#[non_exhaustive]
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum DedupOutcome {
    /// The destination had not seen this `operation_id`; this transaction applied it.
    Fresh,
    /// The destination had already committed this `operation_id` and applied nothing again.
    Replayed,
}

/// A destination committed the business change **and** its dedup result in one transaction — the
/// **destination commit** receipt, the only rung that establishes an exactly-once *effect*, and
/// the only one the substrate never provides on its own.
#[non_exhaustive]
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct DestinationCommit {
    /// Which destination committed — its own identity, not a node id.
    pub destination: String,
    /// Whether this attempt applied the change or found it already applied.
    pub dedup: DedupOutcome,
}

impl DestinationCommit {
    /// A destination-commit receipt.
    pub fn new(destination: impl Into<String>, dedup: DedupOutcome) -> Self {
        Self { destination: destination.into(), dedup }
    }
}

// ── The write receipt ────────────────────────────────────────────────────────

/// What a KV write established, rung by rung.
///
/// Construct receipts through [`WriteReceipt::new`] and the `with_*` builders: the type is
/// `#[non_exhaustive]` so later rungs are additive, and a type an external caller cannot build is
/// a type it cannot test against (the lesson from the AE seam's review, 2026-09-15).
#[non_exhaustive]
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct WriteReceipt {
    /// The logical operation this write belongs to.
    pub operation_id: OperationId,
    /// This delivery attempt.
    pub attempt_id: AttemptId,
    /// The key written.
    pub key: Arc<str>,
    /// A stable hash of the operation's content, used to detect *same identity, different content*
    /// on a retry. A divergence detector, **not** a security binding: it is not a cryptographic
    /// digest and does not defend against a chosen collision (the AE envelope's `sha256` is the
    /// one that must).
    pub content_hash: u64,
    /// The HLC this operation was stamped with. **A retry must reuse it** rather than tick a fresh
    /// one, or the same operation would rank differently under LWW on each attempt; that is what
    /// [`KvHandle::retry_with_receipt`](crate::kv_handle::KvHandle::retry_with_receipt) does.
    pub stamp: u64,
    /// Rung 1.
    pub application: LocalApplication,
    /// Rung 2.
    pub local_durability: LocalDurability,
    /// Rung 3 — empty until PR 4a/4b establish it.
    pub replica_sync: ReplicaSync,
    /// Was the update handed to the gossip fan-out? Propagation is not a rung: it establishes
    /// nothing about any peer's state. `false` means anti-entropy will carry it later.
    pub queued_for_gossip: bool,
    /// The run this write belongs to, carried from the caller beside `operation_id` and minted by no receipt
    /// (adopter-surface X4). A receipt is handed back, not journaled: a reader joins it by `operation_id`.
    pub correlation: Option<String>,
    /// The content hash of the record this write depends on (X4). `None`: a root.
    pub parent: Option<String>,
}

impl WriteReceipt {
    /// A receipt for `operation_id`/`attempt_id` on `key`.
    pub fn new(
        operation_id: OperationId,
        attempt_id: AttemptId,
        key: Arc<str>,
        content_hash: u64,
        stamp: u64,
        application: LocalApplication,
    ) -> Self {
        Self {
            operation_id,
            attempt_id,
            key,
            content_hash,
            stamp,
            application,
            local_durability: LocalDurability::NotConfigured,
            replica_sync: ReplicaSync::default(),
            queued_for_gossip: false,
            correlation: None,
            parent: None,
        }
    }

    /// The causal fields the caller carried (X4): the run's id and the parent record's hash, carried as given.
    pub fn with_causal(mut self, correlation: Option<String>, parent: Option<String>) -> Self {
        self.correlation = correlation;
        self.parent = parent;
        self
    }

    /// Set the local-sync rung.
    pub fn with_local_durability(mut self, d: LocalDurability) -> Self {
        self.local_durability = d;
        self
    }

    /// Record whether the update was queued for gossip.
    pub fn queued(mut self, queued: bool) -> Self {
        self.queued_for_gossip = queued;
        self
    }
}

// ── The commit receipt ───────────────────────────────────────────────────────

/// What a consensus commit established on **this** node.
///
/// The only answer about a commit's durability. `ConsensusResult::Committed` says what was decided and carried a
/// `persisted: bool` until 3.0.0, which read `true` both for a record on disk and for a node that promised nothing.
#[non_exhaustive]
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct CommitReceipt {
    /// The slot committed.
    pub slot: Arc<str>,
    /// The value that won.
    pub value: bytes::Bytes,
    /// The ballot that carried it.
    pub ballot: u64,
    /// Whether the committed record crossed **this node's** persistence barrier. Cluster-wide
    /// agreement is not local durability, and neither implies the other.
    pub local_durability: LocalDurability,
}

impl CommitReceipt {
    /// A commit receipt.
    pub fn new(slot: Arc<str>, value: bytes::Bytes, ballot: u64, local_durability: LocalDurability) -> Self {
        Self { slot, value, ballot, local_durability }
    }
}

/// Why a proposal produced no commit receipt.
#[non_exhaustive]
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum CommitError {
    /// No quorum answered before the deadline. **Not** "the value was not committed": another
    /// node may have committed it, and a later read may find it.
    DeliveryUnknown {
        /// The slot whose fate is unknown.
        slot: Arc<str>,
        /// How many ballots were attempted.
        ballots_tried: u32,
    },
    /// A different value already holds the slot; this proposal lost.
    Superseded {
        /// The slot.
        slot: Arc<str>,
        /// The ballot observed to have superseded it.
        ballot: u64,
    },
    /// **No electorate could be established, so nothing was proposed.**
    ///
    /// A *refusal*, not a [`DeliveryUnknown`](Self::DeliveryUnknown), and the contract turns on the
    /// difference (`docs/design/contracts-receipts.md` §1): a timeout may still commit later, a
    /// refusal never will. The group roster is empty (unknown or unjoined), or holds fewer members
    /// than the group declares — meaning this node's view is partial and its quorum would be
    /// correspondingly too small.
    ElectorateUnavailable {
        /// The slot.
        slot: Arc<str>,
        /// Members visible to this node. `0` = unknown or unjoined group.
        observed_members: usize,
        /// The floor a fresh `MembershipIntent` declares, or `0` when none is declared.
        declared_min: usize,
    },
    /// The group's topology requirement was not met, so no commit was attempted.
    TopologyUnsatisfied {
        /// The slot.
        slot: Arc<str>,
        /// How many distinct failure domains answered.
        distinct: usize,
        /// How many were required.
        required: usize,
    },
    /// **This node is not in the group's roster, so nothing was proposed.** A proposer counts its
    /// own vote toward a quorum drawn from the roster; a vote from outside it is one the electorate
    /// does not contain. A refusal, never a `DeliveryUnknown`: join the group first.
    NotAMember {
        /// The slot.
        slot: Arc<str>,
        /// The group this node is not in.
        group: Arc<str>,
    },
    /// **A safety-sensitive proposal named no electorate group, so nothing was proposed** (post-360
    /// plan row P2, `docs/design/consensus-electorate.md` §8). The node requires
    /// (`consensus_require_electorate`) that a lock, a leader election, a consistent write — any
    /// exclusive outcome — be decided by a group with an electorate declaration, and this proposal's
    /// scope was the whole cluster (`group: None`) or a group with none. A refusal: declare the
    /// electorate (`/gateway/govern/electorate`), or name one (`consensus_electorate`).
    ElectorateNotGoverned {
        /// The slot.
        slot: Arc<str>,
        /// The group proposed to, or `None` for the whole cluster.
        group: Option<Arc<str>>,
    },
    /// **This proposal's electorate is not the acceptors'** (P2): a member holds a later one — a pending
    /// genesis this proposer held was superseded. A refusal; nothing was decided by this proposal. Re-read the
    /// electorate and retry.
    ElectorateStale {
        /// The slot.
        slot: Arc<str>,
        /// The electorate group.
        group: Arc<str>,
        /// This proposer's epoch.
        epoch: u64,
        /// The epoch a member of its electorate reported.
        seen_epoch: u64,
    },
    /// **The electorate and what this node sees disagree, so nothing was proposed** (P2) — a roster that
    /// differs from the members, a slot that names a group proposed outside exactly that group's scope, a
    /// cross-group proposal over an electorate group, a second exclusive default, or a `consensus_electorate`
    /// that disagrees with the fleet's. `detail` says which.
    ElectorateMismatch {
        /// The slot.
        slot: Arc<str>,
        /// The group concerned, if one.
        group: Option<Arc<str>>,
        /// What disagreed.
        detail: Arc<str>,
    },
    /// This node's clock does not agree with the electorate's: nothing was proposed, and nothing will be until it is set right.
    ClockApart {
        slot: Arc<str>,
        detail: Arc<str>,
    },
}

impl std::fmt::Display for CommitError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            CommitError::DeliveryUnknown { slot, ballots_tried } => write!(
                f,
                "delivery unknown for slot {slot} after {ballots_tried} ballots —                  the value may or may not have committed elsewhere"
            ),
            CommitError::Superseded { slot, ballot } => {
                write!(f, "slot {slot} was superseded at ballot {ballot}")
            }
            CommitError::ElectorateUnavailable { slot, observed_members: 0, .. } => write!(
                f,
                "slot {slot}: no electorate — the group roster is empty (unknown or unjoined \
                 group); an election needs members, and absence is not authority"
            ),
            CommitError::ElectorateUnavailable { slot, observed_members, declared_min } => write!(
                f,
                "slot {slot}: no electorate — {observed_members} member(s) visible but the group \
                 declares at least {declared_min}; this node's view is partial"
            ),
            CommitError::TopologyUnsatisfied { slot, distinct, required } => write!(
                f,
                "slot {slot}: {distinct} distinct failure domains answered, {required} required"
            ),
            CommitError::NotAMember { slot, group } => write!(
                f,
                "not a member: slot {slot} belongs to group {group}, whose roster does not hold this node — nothing was proposed"
            ),
            CommitError::ElectorateNotGoverned { slot, group: Some(group) } => write!(
                f,
                "electorate not governed: slot {slot} is safety-sensitive and group {group} has no electorate declaration — nothing was proposed"
            ),
            CommitError::ElectorateStale { slot, group, epoch, seen_epoch } => write!(
                f,
                "electorate stale: slot {slot} on group {group} was proposed at epoch {epoch}, and a member answered for epoch {seen_epoch} — nothing was decided"
            ),
            CommitError::ClockApart { slot, detail } => write!(f, "{slot}: clock apart, nothing was proposed: {detail}"),
            CommitError::ElectorateMismatch { slot, group, detail } => write!(
                f,
                "electorate mismatch: slot {slot}{} — {detail}; nothing was proposed",
                group.as_deref().map(|g| format!(" on group {g}")).unwrap_or_default()
            ),
            CommitError::ElectorateNotGoverned { slot, group: None } => write!(
                f,
                "electorate not governed: slot {slot} is safety-sensitive and the whole cluster is not an electorate group — nothing was proposed"
            ),
        }
    }
}

impl std::error::Error for CommitError {}

// ── Failures ─────────────────────────────────────────────────────────────────

/// Why an operation did not produce the receipt the caller asked for.
///
/// Note what is **not** here: a variant meaning "nothing happened". No verb on this path can
/// establish that.
#[non_exhaustive]
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum ReceiptError {
    /// The same [`OperationId`] was retried with **different content**. The operation is not
    /// re-stamped and nothing is written: an identity that meant two things would make every
    /// receipt about it ambiguous.
    Conflict {
        /// The operation whose content changed.
        operation_id: OperationId,
        /// The content hash the prior attempt carried.
        expected: u64,
        /// The content hash of this attempt.
        found: u64,
    },
    /// The operation's fate is **unknown**: a deadline elapsed with no answer. The rungs that were
    /// established are carried; the rest is unknown, not negative.
    DeliveryUnknown {
        /// What *was* established before the answer stopped coming.
        established: Box<WriteReceipt>,
        /// What the caller was waiting for.
        awaiting: &'static str,
    },
    /// The write was refused before anything was applied — an oversized value, a closed shard.
    Rejected(String),
    /// A **required-sync** write did not establish durability, so **this attempt applied nothing
    /// and gossiped nothing** — no reader, subscriber or peer saw the value as a result of the call.
    ///
    /// **What this does not promise.** That the operation can never become visible here. The WAL
    /// writes a record *before* it syncs it, so a sync that fails may leave the bytes in `wal.bin`,
    /// and a later replay would restore them — the value could appear after a restart even though
    /// the call reported failure. The recovery outcome is **unknown**, and making it permanently
    /// non-applied would need machinery the WAL does not have (a two-phase staging area, or a
    /// compensating record that replay honours). Stated rather than implied, after review found the
    /// first cut claiming the stronger property (2026-09-15).
    ///
    /// This is the one place the substrate *prevents* rather than detects, and it is admissible
    /// because the caller asked for it as a contract (posture rule 3(i)): a write that must be
    /// durable is refused rather than applied and reported as undurable.
    /// `persistence_configured` distinguishes *this node was never able to* from *the attempt failed*.
    DurabilityNotEstablished {
        /// Whether persistence is configured at all on this node.
        persistence_configured: bool,
        /// What the WAL reported, or why it could not be asked.
        reason: String,
    },
    /// **This node's own store refused the write**: its live-entry cap (`max_store_entries`) was reached, so the
    /// local-application rung is [`LocalApplication::Refused`] and nothing above it was attempted — the record was
    /// **not** handed to the WAL and **not** gossiped (engineering review ER43, 2026-11-30). Until then the receipt path
    /// answered `Ok` with `application: Refused` beside a local-sync rung for a record it had appended, and gossiped
    /// it: a receipt could say `on_disk` for a value the node does not hold, and a peer held what the origin refused.
    ///
    /// The gateway answers it `507 store_full`. A tombstone is never refused (it only reduces the live set), and
    /// neither is an overwrite of a key already live.
    ///
    /// **The required-sync path** persists before it applies, so it holds a live-entry slot from before its WAL sync
    /// until its apply (`store::reserve_slot`; ER43's review, S1): a write the cap refuses is refused before the WAL is
    /// touched, and once the record is synced no other write can take its slot, so the record synced is the record
    /// applied. A record a peer sends that the store refuses is not appended either. So a value answered `StoreFull`
    /// is on no WAL of this node, and this node's disk does not bring it back at a restart (a peer holding the same
    /// value can, by anti-entropy). Replay applies no cap (`store::apply_and_notify_uncapped`).
    StoreFull {
        /// The key the store refused.
        key: Arc<str>,
        /// The live-entry cap the store is at.
        cap: usize,
    },
}

impl std::fmt::Display for ReceiptError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            ReceiptError::Conflict { operation_id, expected, found } => write!(
                f,
                "operation {operation_id} was retried with different content \
                 (content hash {expected:016x} then {found:016x}); nothing was written"
            ),
            ReceiptError::DeliveryUnknown { awaiting, established } => write!(
                f,
                "delivery unknown while awaiting {awaiting}; established so far: applied={:?}, durability={:?}",
                established.application, established.local_durability
            ),
            ReceiptError::Rejected(why) => write!(f, "write rejected: {why}"),
            ReceiptError::DurabilityNotEstablished { persistence_configured: false, .. } => f.write_str(
                "a required-sync write was refused: this node has no persistence configured, so it \
                 cannot establish durability; nothing was applied",
            ),
            ReceiptError::DurabilityNotEstablished { reason, .. } => write!(
                f,
                "a required-sync write did not establish durability ({reason}); this attempt applied nothing"
            ),
            ReceiptError::StoreFull { key, cap } => write!(
                f,
                "store_full: this node's store is at its live-entry cap (max_store_entries = {cap}) and refused \
                 {key}; nothing was applied, and the record was neither appended to the WAL nor gossiped"
            ),
        }
    }
}

impl std::error::Error for ReceiptError {}

/// A **specified, portable** content hash for conflict detection (see
/// [`WriteReceipt::content_hash`]).
///
/// **FNV-1a, 64-bit**, over a canonical encoding: the key's UTF-8 bytes, a `0x00` separator, the
/// value's bytes, and a final `0x01`/`0x00` tombstone byte. Length-prefix-free but unambiguous,
/// because the separator cannot occur in the key (a `str` may contain NUL, so the key length is
/// mixed in first — see the encoding below).
///
/// The first cut used `ahash` with fixed seeds, which is **not** an interchange format: aHash
/// documents that its output may differ across versions and CPU features, so the same unchanged
/// operation retried on a different build could hash differently and raise a false
/// [`ReceiptError::Conflict`] (found by review, 2026-09-15). A receipt that travels between nodes
/// needs an algorithm that is specified, not merely seeded. Pinned by golden vectors in this
/// module's tests.
///
/// This is a **divergence detector, not a security binding**: FNV-1a is not collision-resistant and
/// an adversary who chooses both contents can collide it. Where a binding must resist that — the AE
/// action envelope's argument digest — a cryptographic hash is used instead.
pub fn content_hash(key: &str, value: &[u8], is_tombstone: bool) -> u64 {
    const OFFSET_BASIS: u64 = 0xcbf2_9ce4_8422_2325;
    const PRIME: u64 = 0x0000_0100_0000_01b3;
    let mut h = OFFSET_BASIS;
    let mut feed = |bytes: &[u8]| {
        for b in bytes {
            h ^= *b as u64;
            h = h.wrapping_mul(PRIME);
        }
    };
    // Canonical encoding: key length (8 bytes, big-endian) ‖ key ‖ 0x00 ‖ value ‖ tombstone byte.
    // The length prefix makes ("ab", "c") and ("a", "bc") distinct whatever the bytes contain.
    feed(&(key.len() as u64).to_be_bytes());
    feed(key.as_bytes());
    feed(&[0x00]);
    feed(value);
    feed(&[if is_tombstone { 0x01 } else { 0x00 }]);
    h
}

#[cfg(test)]
mod tests {
    use super::*;

    /// The gateway JSON and both SDKs read these four strings (item 1 PR 7). A rename is a wire
    /// change: this pin moves only in the open.
    #[test]
    fn the_durability_tags_are_the_wire_vocabulary() {
        assert_eq!(LocalDurability::OnDisk.tag(), "on_disk");
        assert_eq!(LocalDurability::Buffered.tag(), "buffered");
        assert_eq!(LocalDurability::NotConfigured.tag(), "not_configured");
        assert_eq!(LocalDurability::Failed("disk".into()).tag(), "failed");
        assert_eq!(LocalDurability::Unknown("late".into()).tag(), "unknown");
        assert_eq!(LocalDurability::Failed("disk".into()).failure_reason(), Some("disk"));
        assert_eq!(LocalDurability::Failed("disk".into()).json_explanation(), Some(("local_durability_error", "disk")));
        assert_eq!(LocalDurability::Unknown("late".into()).json_explanation(), Some(("local_durability_detail", "late")));
        assert_eq!(LocalDurability::Unknown("late".into()).failure_reason(), None, "an unknown is no failure");
        for state in [LocalDurability::OnDisk, LocalDurability::Buffered, LocalDurability::NotConfigured] {
            assert_eq!(state.json_explanation(), None, "{state:?} explains nothing");
            assert_eq!(state.failure_reason(), None, "{state:?} carries no failure reason");
        }
    }

    /// The gateway's KV receipts answer rung 1 as `"application"` (engineering review ER43): the same pin, for the
    /// same reason — a rename is a wire change.
    #[test]
    fn the_application_tags_are_the_wire_vocabulary() {
        assert_eq!(LocalApplication::Applied.tag(), "applied");
        assert_eq!(LocalApplication::AlreadyCurrent.tag(), "already_current");
        assert_eq!(LocalApplication::Superseded.tag(), "superseded");
        assert_eq!(LocalApplication::Refused.tag(), "refused");
    }

    #[test]
    fn a_receipt_names_its_rung_and_nothing_above_it() {
        let op = OperationId::new("op-1");
        let r = WriteReceipt::new(
            op.clone(),
            AttemptId::of(&op, 1),
            Arc::from("k"),
            content_hash("k", b"v", false),
            42,
            LocalApplication::Applied,
        );
        // Applied says nothing about disk, and the default durability claims nothing.
        assert_eq!(r.application, LocalApplication::Applied);
        assert_eq!(r.local_durability, LocalDurability::NotConfigured);
        assert!(!r.local_durability.is_durable());
        // Nor about any peer.
        assert!(r.replica_sync.persisted_by.is_empty());
        // Only OnDisk establishes durability — Buffered and Failed do not.
        assert!(LocalDurability::OnDisk.is_durable());
        assert!(!LocalDurability::Buffered.is_durable());
        assert!(!LocalDurability::Failed("writer gone".into()).is_durable());
        assert!(!LocalDurability::Unknown("late".into()).is_durable());
        assert!(!LocalDurability::NotConfigured.is_durable());
    }

    #[test]
    fn attempts_are_distinguishable_and_the_operation_is_stable() {
        let op = OperationId::new("payment-7");
        let a1 = AttemptId::of(&op, 1);
        let a2 = AttemptId::of(&op, 2);
        assert_ne!(a1, a2, "attempts differ");
        assert_eq!(a1.as_str(), "payment-7#1");
        assert_eq!(op.as_str(), "payment-7", "the operation identity is the caller's, unchanged");
    }

    #[test]
    fn the_content_hash_is_stable_and_separates_content() {
        assert_eq!(content_hash("k", b"v", false), content_hash("k", b"v", false));
        assert_ne!(content_hash("k", b"v", false), content_hash("k", b"w", false));
        assert_ne!(content_hash("k", b"v", false), content_hash("j", b"v", false));
        assert_ne!(content_hash("k", b"", false), content_hash("k", b"", true), "a tombstone is not an empty value");
        // The length prefix keeps a key/value split unambiguous.
        assert_ne!(content_hash("ab", b"c", false), content_hash("a", b"bc", false));
    }

    /// **Golden vectors.** The receipt's hash is an interchange value — a retry may be issued by a
    /// different build on different hardware, and a hash that drifted would raise a false
    /// `Conflict`. These pin FNV-1a/64 over the canonical encoding; a change to either must fail
    /// here and be a deliberate, versioned decision (review, 2026-09-15).
    #[test]
    fn content_hash_golden_vectors() {
        // Computed from the specification: FNV-1a 64 over
        // len(key) as 8 big-endian bytes ‖ key ‖ 0x00 ‖ value ‖ tombstone byte.
        fn expected(key: &str, value: &[u8], tomb: bool) -> u64 {
            let mut bytes = Vec::new();
            bytes.extend_from_slice(&(key.len() as u64).to_be_bytes());
            bytes.extend_from_slice(key.as_bytes());
            bytes.push(0x00);
            bytes.extend_from_slice(value);
            bytes.push(if tomb { 0x01 } else { 0x00 });
            let mut h: u64 = 0xcbf2_9ce4_8422_2325;
            for b in bytes {
                h ^= b as u64;
                h = h.wrapping_mul(0x0000_0100_0000_01b3);
            }
            h
        }
        for (k, v, t) in [("", &b""[..], false), ("k", b"v", false), ("k", b"v", true), ("user/1", b"hello world", false)] {
            assert_eq!(content_hash(k, v, t), expected(k, v, t), "key={k:?} value={v:?} tombstone={t}");
        }
        // Fixed literals, so a silent algorithm swap cannot pass by recomputing itself. These were
        // verified against an independent implementation of FNV-1a/64 over the same canonical
        // encoding, not copied from this code's output.
        assert_eq!(content_hash("", b"", false), 0x69d3_07cc_20f6_ef8d);
        assert_eq!(content_hash("k", b"v", false), 0xa498_890a_4e8a_2eaf);
        assert_eq!(content_hash("k", b"v", true), 0xa498_880a_4e8a_2cfc);
        assert_eq!(content_hash("user/1", b"hello world", false), 0x2565_4ee1_ba96_29b0);
    }

    #[test]
    fn an_application_outcome_says_whether_the_value_is_current() {
        assert!(LocalApplication::Applied.is_current());
        assert!(LocalApplication::AlreadyCurrent.is_current(), "an idempotent retry is current, not superseded");
        assert!(!LocalApplication::Superseded.is_current());
        assert!(!LocalApplication::Refused.is_current(), "a capacity refusal is not a supersession");
    }

    #[test]
    fn delivery_unknown_carries_what_was_established() {
        let op = OperationId::new("op-2");
        let established = WriteReceipt::new(
            op.clone(),
            AttemptId::of(&op, 1),
            Arc::from("k"),
            0,
            7,
            LocalApplication::Applied,
        )
        .with_local_durability(LocalDurability::OnDisk);
        let e = ReceiptError::DeliveryUnknown { established: Box::new(established), awaiting: "replica sync" };
        let text = e.to_string();
        assert!(text.contains("delivery unknown"), "{text}");
        assert!(text.contains("OnDisk"), "the rungs established are carried, not discarded: {text}");
    }
}
