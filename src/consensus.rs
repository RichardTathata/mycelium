//! Consensus — single-decree agreement (prepare, propose, commit) built on the signal mesh.
//!
//! Lightweight Group-level and System-level agreement built on top of the
//! epidemic signal layer. Single-decree Paxos over gossip:
//!
//! ```text
//! Prepare → (promises, each reporting what it accepted) →
//!   Propose (the highest-ballot reported value, or the proposer's own) →
//!   (votes bound to that value) → Commit → KV committed/{slot}
//! ```
//!
//! The prepare phase (2.30.0) is what makes a value a quorum accepted reach every later proposer:
//! before it, a proposer learned an accepted value only from a refusal, and a strictly higher ballot
//! is never refused — so two proposers could commit different values for one slot on a stable
//! roster. See [`ConsensusMsg::PrepareTerm`].
//!
//! Committed values are written to the Layer 1 KV store at
//! `consensus/committed/{slot}` and anti-entropy synced to late joiners.
//!
//! See [`crate::ConsensusHandle::group_propose`] and [`crate::ConsensusHandle::cluster_propose`] for
//! the entry points. [`GossipAgent::start_consensus_listener`] must be called
//! on every node that should participate as a voter.
//!
//! # Design notes
//!
//! - **Ballot numbering** (from SCP §6.2): a counter stored at `consensus/ballot/{slot}`, a liveness
//!   aid kept across commits so a proposer usually draws above the last ballot. It is last-writer-wins,
//!   not monotonic across nodes; `consensus/decided/{slot}`, the floor a commit sets, and each acceptor's
//!   promise keep a draw above what it has seen.
//! - **Group-scoped votes**: votes are broadcast to the group, but only the proposer counts them and
//!   commits; if it crashes after a quorum accepted, the next proposer's prepare phase finishes it.
//! - **Signing**: with `tls`, every consensus payload is Ed25519-signed and a vote or proposal must be
//!   signed by the node it names; without it, trusted-domain only. Byzantine fault tolerance is out of
//!   scope.
//! - **Quorum slices** (optional, SCP §3.1): nodes may declare trust sets via
//!   [`ConsensusHandle::declare_trust`](crate::ConsensusHandle::declare_trust). With `use_trust_slices` the proposer's tally counts only
//!   votes from its declared set — a fixed *eligible* voter set. The quorum size is still simple
//!   majority (or `quorum_size`) over the observed roster; slice-based quorum *intersection* is a
//!   future extension. **Safety-sensitive use** therefore means: `quorum_size` fixed,
//!   `use_trust_slices` on with every voter declaring the same set, `count_opaque_as_absent`
//!   off, and membership changes outside the supported profile — the quorum is derived from
//!   what this node *observes*, so intersection across a membership change is an assumption,
//!   not a consequence of value-bound votes. The eligibility filter is pinned by
//!   `lib_tests::test_trust_slice_filters_votes` (a vote from outside the declared set is not
//!   counted) and `test_trust_slice_admits_trusted_vote`.

use crate::agent::{emit_signal, emit_signal_async, make_gossip_update, TaskCtx};
use crate::config::{GroupTopologyPolicy, TopologyEnforcement};
use crate::framing::{
    dispatch_gossip_send, dispatch_gossip_try_send, make_kv_wire_msg,
    sync_entry_from, ForwardHint, GossipUpdate,
};
use crate::locality::LocalityPath;
use crate::node_id::NodeId;
use crate::signal::{grp_prefix, signal_kind, Signal, SignalScope};
use crate::store::{apply_and_notify, scan_kv_prefix};
use ahash::{AHashMap, AHashSet};
use bytes::Bytes;
use std::{
    sync::Arc,
    time::Duration,
};
use tokio::{
    sync::{mpsc, oneshot, watch},
    time,
};

/// Configuration for a single consensus round.
///
/// Use [`ConsensusConfig::default`] and override only what you need. When
/// `quorum_size` is 0, the library computes majority from the live group
/// membership or peer count at proposal time.
///
/// `#[non_exhaustive]` since 3.0.0, so a setting added later breaks no caller: outside this crate, start from
/// `ConsensusConfig::default()` and assign what differs (`docs/guide/deprecations.md` §266).
#[derive(Clone, Debug)]
#[non_exhaustive]
pub struct ConsensusConfig {
    /// Minimum number of distinct voters needed to commit.
    ///
    /// `0` = auto: `floor(N / 2) + 1` where N is the group member count
    /// (for [`group_propose`](crate::ConsensusHandle::group_propose)) or the
    /// known peer count + 1 (for
    /// [`cluster_propose`](crate::ConsensusHandle::cluster_propose)).
    pub quorum_size:    usize,
    /// How long each phase of a ballot attempt waits — the promises of the prepare phase (2.30.0),
    /// then the votes — before the attempt is declared failed. A ballot can take up to twice this.
    pub phase1_timeout: Duration,
    /// Maximum number of ballot attempts before returning [`ConsensusResult::Timeout`].
    pub max_ballots:    u32,
    /// How long, counted from the call, this proposal may spend waiting for **other proposers**: standing back between
    /// ballots while one it lost to finishes, and, once its own are spent, waiting to hear what one decided. Each wait has
    /// a bound of its own too: 500 ms between two ballots, `phase1_timeout` after the last. It does not bound the ballots.
    /// A caller with a deadline sets what is left of it; [`Duration::ZERO`] waits for nobody. Default: `Duration::MAX`.
    pub rival_wait: Duration,
    /// Report `Committed` only for a decision whose votes **this node counted**, never for one it read in the slot
    /// ([`ConsensusEngine::settle`]): a decision record carries no votes and any member can write one, so a verb whose
    /// success is authority does not rest on it (`docs/wiki/dev/owner-signed-records.md`). Such a decision is then
    /// `AlreadyDecided`.
    pub(crate) counted_here: bool,
    /// Maximum random sleep (ms) before each ballot retry. Breaks lock-step livelock
    /// when two proposers increment their ballots in unison and repeatedly Nack each
    /// other. Two proposers sleeping for independent durations in `[0, N)` ms will
    /// rarely collide on the next retry; the first to wake succeeds.
    ///
    /// `0` disables jitter (not recommended outside tests). Default: `250`, several times a ballot whose promises and votes go to disk
    /// before they are answered; with less, rivals stay in step until their ballots are spent. Nothing waits after the last ballot, nor a proposal that wins its first.
    pub ballot_retry_jitter_ms: u64,

    /// When `true`, group members that have a fresh `is_opaque: true` pheromone
    /// entry in Layer I (`load/{node_id}/{any kind}`) are excluded from the
    /// member count used to compute quorum. Prevents ballots from timing out
    /// waiting for overloaded voters.
    ///
    /// Requires `manage_opacity` writing pheromone trails (Fix B) to be effective.
    /// Default: `false`.
    ///
    /// **Availability trade-off**: the effective quorum is floored at 1 (a single
    /// transparent node can commit). When all members are simultaneously opaque, a
    /// lone transparent node satisfies quorum. Set `quorum_size` explicitly to
    /// prevent this if your correctness model requires a minimum voter count
    /// regardless of opacity.
    pub count_opaque_as_absent: bool,

    /// When `true`, this node will not vote in consensus rounds while any of its
    /// managed `load/{node_id}/*` entries show `is_opaque: true`. The node neither
    /// votes nor nacks — it silently drops `PROPOSE` messages while overloaded.
    /// Default: `false`.
    ///
    /// **Liveness risk**: if all nodes are simultaneously opaque, every ballot
    /// times out indefinitely. Set `max_abstain_ballots > 0` to automatically
    /// relax the abstain rule after that many consecutive abstentions, guaranteeing
    /// liveness at the cost of accepting votes from temporarily overloaded nodes.
    pub abstain_when_opaque: bool,

    /// When `true`, the proposer counts only votes from nodes in its own trust
    /// slice declared via [`ConsensusHandle::declare_trust`](crate::ConsensusHandle::declare_trust). If no slice is declared
    /// for the group, all votes are counted (same as `false`). Default: `false`.
    pub use_trust_slices: bool,

    /// When `true`, `group_propose` calls [`suggest_leader`](crate::ConsensusHandle::suggest_leader)
    /// before entering the ballot loop. If the suggested leader is not this node, an additional
    /// deferral of `ballot_retry_jitter_ms`, 50 ms at most, is applied, giving the healthier peer a window to
    /// win the first ballot unopposed.
    ///
    /// Uses [`SENDER_LOG_WINDOW`](crate::signal::SENDER_LOG_WINDOW) as the `max_age` for
    /// pheromone freshness. Default: `false`.
    ///
    /// **Note**: in `group_propose`, suggestion is based on pheromone load + trust counts
    /// within the group. In `cluster_propose`, suggestion defers this node if it is not the
    /// lowest-load proposer among all peers that have written a `consensus.propose` trail.
    pub use_suggest_leader: bool,

    /// Maximum consecutive ballot attempts during which this node may abstain due to
    /// `abstain_when_opaque`. After this many consecutive abstentions, the node votes
    /// regardless of its opacity state, guaranteeing liveness even when all nodes are
    /// simultaneously overloaded.
    ///
    /// `0` = no limit (always abstain when opaque). Default: `0`.
    pub max_abstain_ballots: u32,

    /// When `Some(secs)`, the commitment is **epoch-leased** rather than permanent:
    /// readers ([`consensus_get`](crate::ConsensusHandle::consensus_get),
    /// `GET /consensus/{slot}`) treat the committed value as absent once
    /// `now − commit_time > secs`, and the slot reopens for re-proposal.
    ///
    /// The lease window is written with the decision and gossips like any other key: since 2.32.0
    /// (row A) in the decision's lifecycle record under `consensus/life/`, which also names its
    /// ballot and value digest (and as the 8-byte `consensus/lease/{slot}`, which no reader decides by) — the same
    /// evaporation convention capability entries use
    /// ([`CapEntry::is_fresh`](crate::CapEntry::is_fresh)). No background task, no
    /// renewal RPC: an expired lease is simply no longer acted upon.
    ///
    /// **Renewal** is a fresh quorum round: re-propose the *same* value while the
    /// lease is live (allowed; refreshes the commit timestamp), or any value after
    /// expiry (the slot has reopened). Proposing a *different* value while the lease
    /// is live returns [`ConsensusResult::Superseded`], same as a permanent commit.
    ///
    /// `None` (default) = permanent commitment; behaviour is unchanged.
    pub committed_lease_secs: Option<u64>,

    /// **This proposal decides an exclusive outcome** — a lock, a leader, a single writer, anything a
    /// second holder would corrupt (post-360 plan row P2). A slot in a
    /// [`SAFETY_SLOT_FAMILIES`](crate::SAFETY_SLOT_FAMILIES) family (`lock/`, `leader/`, `consistent/`)
    /// is safety-sensitive whatever this says. On a node with `consensus_require_electorate`, a
    /// safety-sensitive proposal whose scope is not an electorate group is refused
    /// [`ConsensusResult::ElectorateNotGoverned`]. Default `false`.
    pub safety_sensitive: bool,
}

impl Default for ConsensusConfig {
    fn default() -> Self {
        Self {
            quorum_size:             0,
            phase1_timeout:          Duration::from_secs(5),
            max_ballots:             3,
            rival_wait:              Duration::MAX,
            counted_here:            false,
            ballot_retry_jitter_ms:  250,
            count_opaque_as_absent:  false,
            abstain_when_opaque:     false,
            use_trust_slices:        false,
            use_suggest_leader:      false,
            max_abstain_ballots:     0,
            committed_lease_secs:    None,
            safety_sensitive:        false,
        }
    }
}

/// Per-group quorum requirement for [`crate::ConsensusHandle::cross_group_propose`].
///
/// Each entry describes one named capability group and the fraction of its
/// members that must accept before the proposal can commit across all groups.
#[derive(Clone, Debug, serde::Serialize, serde::Deserialize)]
pub struct GroupQuorum {
    /// Name of the capability group (matches the name used in [`MeshHandle::join_group`](crate::MeshHandle::join_group)).
    pub group: String,
    /// Fraction of group members required to accept. `0.5` means strict majority.
    /// Clamped to `(0.0, 1.0]` at runtime.
    pub quorum: f32,
    /// When `true`, this group acts as a ratification / compliance gate: it must
    /// reach its quorum fraction independently of all other groups. No additional
    /// wire semantics — the effect is simply that this group cannot be outweighed
    /// by others (the commit condition already requires all groups to pass).
    pub veto: bool,
}

/// Outcome of a [`group_propose`](crate::ConsensusHandle::group_propose) or
/// [`cluster_propose`](crate::ConsensusHandle::cluster_propose) call.
///
/// **`#[non_exhaustive]` since 2026-09-24.** A `_` arm is required, and it must **fail closed**:
/// a future refusal variant read as success is exactly the class of bug
/// [`ElectorateUnavailable`](Self::ElectorateUnavailable) exists to end. Same discipline as
/// `CallRefusal` and `CommitmentRefusal` (v2.13.0).
#[derive(Clone, Debug)]
#[non_exhaustive]
pub enum ConsensusResult {
    /// Quorum reached and the value was committed to the KV store: by this proposal, or by another proposer whose
    /// prepare phase adopted this proposal's own acceptance and carried it through.
    ///
    /// **The two rest on different evidence.** In the first this node counted the votes. In the second it has its own
    /// acceptor's acceptance of the proposal, and one gossiped decision record that names it: that record carries no votes,
    /// is not signed, and could have been written by any member that heard the proposal. Where that difference matters, fence
    /// on the token at the resource. `elect_leader` answers `Decided` only for votes it counted, and a seat claim takes effect
    /// only for them.
    ///
    /// This says what the electorate decided, and nothing about **this node's disk**: the commit's local durability is
    /// on the receipt, [`cluster_propose_receipt`](crate::ConsensusHandle::cluster_propose_receipt) and its siblings
    /// for a group, a cross-group and an exclusive proposal, as [`LocalDurability`](crate::LocalDurability). A failed
    /// write is also logged at `error` with the slot.
    Committed {
        slot:   Arc<str>,
        value:  Bytes,
        ballot: u64,
    },
    /// Every ballot was spent without a commit, and this node sees no decision in the slot. It is not "not decided": a
    /// value this proposal had accepted anywhere may still be carried through by another proposer.
    ///
    /// The slot is read before this is answered, so a decision this node holds by then is reported as `Committed` (this
    /// proposal's own, adopted and committed by another proposer), [`AlreadyDecided`](Self::AlreadyDecided) or
    /// [`Superseded`](Self::Superseded). How long it waits for one is [`ConsensusConfig::rival_wait`].
    Timeout {
        slot:          Arc<str>,
        ballots_tried: u32,
        /// Votes counted in the latest attempt whose vote phase ran out without a commit or a refusal.
        ///
        /// In `propose` (one group) the proposer's own vote is included; `0` if no attempt got that
        /// far. Since 2.30.0 a partition or a promise shortfall ends an attempt in the prepare phase,
        /// so this does **not** tell them apart — it may read `0` or an earlier attempt's count. The cause of a
        /// timeout is the `reason` label on `mycelium_consensus_timeouts_total` (`metrics`): `no_voters`,
        /// `promise_short`, `contended`, `blocked`, `quorum_short`. In `cross_propose` it is the sum of
        /// the last attempt's accepts across the groups.
        votes_last_ballot: usize,
        /// Quorum size that was required (as computed at proposal time).
        ///
        /// Compare to `votes_last_ballot` to understand how far off quorum was. In `cross_propose` it is the sum of
        /// each group's quorum, as `votes_last_ballot` is the sum of each group's accepts — a total, so it does not
        /// say which group fell short (before ER36 it was the number of groups; `deprecations.md` §217).
        quorum_required: usize,
    },
    /// The slot was decided for **another** value: another proposer committed first, or (2.30.0) this
    /// proposal's prepare phase found a value a quorum had already accepted and committed that instead.
    /// The committed value is readable via [`consensus_get`](crate::ConsensusHandle::consensus_get).
    Superseded {
        slot:   Arc<str>,
        ballot: u64,
    },
    /// **The electorate could not be established, so no decision was attempted.**
    ///
    /// Either the group roster this node can see is **empty** — an unknown group, or one nobody
    /// has joined — or it holds **fewer members than the group declares** through a fresh
    /// `MembershipIntent { min }`, meaning this node's view is partial.
    ///
    /// **Why this is a refusal and not a singleton election.** Until 2026-09-24 an empty roster
    /// was counted as `members.len().max(1)` — one member, quorum one — and the proposer's own
    /// self-vote satisfied it. Every node therefore committed its own candidate unopposed: *N*
    /// singleton elections wearing the shape of one, converging afterwards by LWW if they
    /// converged at all. The defect was not the arithmetic; it was that **"I cannot see members"
    /// silently meant "I have authority to decide alone."**
    ///
    /// A singleton election remains entirely legitimate — when the roster **explicitly** holds one
    /// member. What is refused is inferring that authority from *absence*.
    ///
    /// The caller's options are to join the group, wait for the roster to converge, or (if it
    /// genuinely intends solo authority) establish a one-member group explicitly.
    ElectorateUnavailable {
        slot:  Arc<str>,
        group: Arc<str>,
        /// Members visible to this node in `grp/{group}/` at proposal time. `0` = unknown or
        /// unjoined group.
        observed_members: usize,
        /// The floor a fresh `MembershipIntent` declares for this group, or `0` when none is
        /// declared. `observed_members < declared_min` means this node's view is partial.
        declared_min: usize,
    },
    /// **This node is not in the group's roster, so it may not propose to the group.**
    ///
    /// A proposer counts its own promise and its own vote, and the quorum it needs is computed
    /// from the roster — which, until 2.32.0, it need not have been in. A stranger's self-vote is
    /// a vote the electorate does not contain: on a one-member group it decided alone, and on a
    /// larger group two strangers with disjoint acceptors could each reach quorum, since the
    /// quorums need not intersect in a member. Refused by name at the engine's door, before
    /// anything leaves, so nothing is in flight; `cluster_propose` has no roster and is unaffected.
    /// Join the group first — `mesh().join_group`, or `/gateway/govern/group` for a governed one.
    NotAMember {
        slot:  Arc<str>,
        group: Arc<str>,
    },
    /// **A safety-sensitive proposal named no electorate group, so nothing was proposed** (post-360
    /// plan row P2, `docs/design/consensus-electorate.md` §8).
    ///
    /// The node requires (`consensus_require_electorate`) that an exclusive outcome be decided by a
    /// group with an electorate declaration — a fixed set named as a group, whose membership moves only
    /// through governance — and this proposal's scope was the whole cluster (`group: None`), whose
    /// electorate is discovery, or a group with no declaration. Refused at the engine's door, before
    /// anything leaves. Declare the electorate (`declare_electorate`, `/gateway/govern/electorate`),
    /// or name one for the cluster-scoped verbs (`consensus_electorate`).
    ElectorateNotGoverned {
        slot:  Arc<str>,
        group: Option<Arc<str>>,
    },
    /// **This node's clock does not agree with the electorate's, so it proposed nothing.** The end of a lease and the fencing token come from
    /// the proposer's clock: from one that is ahead a lock would be held until that time, and from one that is behind it has ended for everybody
    /// else while its holder goes by it. Each acceptor says with its promise what time it has. Where no quorum's clocks are within
    /// `max_clock_drift_ms` of this node's, or this node's own stamps are more than twice that ahead of its clock, nothing is proposed. `detail` says which, and by
    /// how much. Set the clock right; after a clock that was ahead, restart the node too. A lease it holds goes on to its end.
    ClockApart {
        slot:   Arc<str>,
        detail: Arc<str>,
    },
    /// **This proposal's electorate is not the acceptors'** (P2, #601's review). A proposal on an
    /// electorate group carries the proposer's epoch and digest, and an acceptor answers only for its
    /// own — so a proposer still holding a pending genesis that was superseded cannot gather a quorum
    /// from members that adopted the later one. `epoch` is this proposer's, `seen_epoch` the one a member
    /// of its electorate reported. Nothing was decided by this proposal; re-read the electorate and retry.
    ElectorateStale {
        slot:       Arc<str>,
        group:      Arc<str>,
        epoch:      u64,
        seen_epoch: u64,
    },
    /// **The electorate and what this node sees disagree, so nothing was proposed** (P2). Either the
    /// group roster differs from the member set (a member joined or left an electorate whose membership is
    /// fixed at genesis — counted as a tripwire, never counted as a vote), a genesis value does not fit or would be
    /// a second default, the slot is not this group's to decide, a cross-group proposal names an electorate group,
    /// yet, or this node's `consensus_electorate` disagrees with the fleet's exclusive default. `detail` says
    /// which.
    ElectorateMismatch {
        slot:   Arc<str>,
        group:  Option<Arc<str>>,
        detail: Arc<str>,
    },

    /// **The slot is already decided for exactly this value, so nothing was proposed** (engineering review ER29,
    /// R11-06). A re-proposal of the value a live decision holds, with no lease to renew, used to be
    /// [`Superseded`](Self::Superseded), whose doc says *another* value won — which none did. It is not
    /// [`Committed`](Self::Committed) either: no ballot ran, so this call has no commit, no `persisted` and no receipt to
    /// claim, and a retried exclusive verb must not read it as having won now. The value is readable via
    /// [`consensus_get`](crate::ConsensusHandle::consensus_get). The verbs built on this result read it as they read
    /// `Superseded`: `consistent_set` answers `ConsistencyError::Superseded`, the receipt path `CommitError::Superseded`,
    /// the gateway's routes `409 superseded`; `try_lock`, `distributed_lock` and the gateway's lock route do too, unless
    /// the slot's decision is this acquire's own envelope (its proposer this node, its value this acquire's nonce),
    /// which they grant (#1116, as after a `Timeout`).
    /// A leased slot's same-value re-proposal is still a renewal, and a carry ballot never stops here. **A renewal that was
    /// not decided is [`Timeout`](Self::Timeout)**, although the term it wanted to extend still stands: this result would
    /// tell its caller that the lease goes on.
    AlreadyDecided {
        slot:   Arc<str>,
        ballot: u64,
    },

    /// Quorum size was met but the Hard topology gate was not satisfied — too
    /// few distinct domains at `spread_depth`. The proposal is **not** committed.
    /// The caller decides whether to retry, wait for more diverse voters to
    /// come online, or surface the failure.
    ///
    /// Hard enforcement never silently degrades: it is better to refuse a
    /// fault-isolated write than to commit one that doesn't satisfy the
    /// operator-stated redundancy contract.
    TopologyUnsatisfied {
        slot:             Arc<str>,
        ballot:           u64,
        voters_seen:      usize,
        quorum_required:  usize,
        distinct_domains: usize,
        domains_required: usize,
        spread_depth:     usize,
    },
}

use crate::agent::electorate::{Completion, ElectorateDecl, PredecessorDrop, Retirement};

/// What a proposal on an electorate group carries through the ballot loop (P2).
#[derive(Clone, Debug)]
pub(crate) struct ElectorateTag {
    /// The proposer's epoch (0 for a genesis).
    pub(crate) epoch:  u64,
    /// The electorate's digest (zero for a genesis).
    pub(crate) digest: [u8; 32],
    /// Votes are counted only from these members (`NodeId::id_hash`).
    pub(crate) voters: AHashSet<u64>,
    /// A strict majority of the members; every member for a genesis.
    pub(crate) quorum: usize,
    /// What the proposal is — an ordinary slot, the group's retirement, or a genesis attempt — with the group, as
    /// the gate needs. A genesis's, a retirement's and a completion's commit carries a certificate.
    pub(crate) gate:   Gate,
    /// **A carry ballot** (migration step 3, `agent::migration`), naming the retired predecessor it carries from:
    /// the value is that predecessor's acceptance, proposed into this group whatever this node's decision records
    /// say about the slot — the committed-but-unpropagated value is exactly what a carry exists to bring over — and
    /// admitted, at the door and at every acceptor (`CarryPrepare` / `CarryPropose`), once that predecessor's
    /// retirement is visible, before the completion. `None` for every other proposal.
    pub(crate) carry:  Option<Arc<str>>,
}

/// Which way a claim on an electorate group passes the gate (round 2 of #601's review, finding 1; round 4).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum GateKind {
    /// An ordinary slot of the group: passes while this node holds the epoch it names and has not closed the group.
    Ordinary,
    /// The group's retirement — or a close before a manifest is reported: **closes the group for good** first, once
    /// no ordinary claim is in flight. A refused claim leaves only what is durable closed (round 4, finding 4).
    Retire,
    /// A genesis attempt at this epoch: refused once this node adopted an electorate for the group or touched a
    /// later attempt; it records the attempt it touched, which an adoption of an earlier one then refuses.
    Genesis(u64),
}

/// A claim's electorate: the group, the epoch it is made at, and its kind.
#[derive(Clone, Debug)]
pub(crate) struct Gate {
    pub(crate) group: Arc<str>,
    /// The slot the claim is for — tagged with the group in the acceptor memory, so a retired member's manifest
    /// can name every slot it holds state for *in this group* (migration step 2).
    pub(crate) slot:  Arc<str>,
    pub(crate) epoch: u64,
    pub(crate) kind:  GateKind,
}

/// **The gate's key**, per electorate group (`TaskCtx::electorate_fences`): every claim and adoption on the group
/// passes one `compute` on it, so their order is the order the supersession argument (§8.4) and the close (§8.3)
/// need. Pure data, rewritten whole by each `compute`.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub(crate) struct FenceState {
    /// The group is closed for ordinary claims: this node promised its retirement, or closed it before reporting a
    /// manifest to its successor.
    pub(crate) closed:   bool,
    /// Ordinary claims between their gate decision and their claim.
    pub(crate) inflight: u32,
    /// Closing claims between raising `closed` and settling it.
    pub(crate) closing:  u32,
    /// Genesis claims between their gate decision and their claim.
    pub(crate) opening:  u32,
    /// The highest genesis attempt this node's acceptor promised or accepted.
    pub(crate) touched:  u64,
    /// The genesis attempt this node adopted (0: none).
    pub(crate) adopted:  u64,
}

impl ElectorateTag {
    /// Whether a member's refusal says this proposer is behind: the member is in this electorate and
    /// names a later epoch under another electorate's digest (a genesis that superseded this one). A member
    /// behind names an earlier epoch, and simply does not vote.
    fn knows_a_later_electorate(&self, voter: &NodeId, epoch: u64, digest: &[u8; 32]) -> bool {
        self.voters.contains(&voter.id_hash()) && epoch > self.epoch && *digest != self.digest
    }

    fn of(d: &ElectorateDecl, kind: GateKind, slot: &Arc<str>) -> Self {
        Self {
            epoch: d.epoch, digest: d.digest(), quorum: d.quorum(),
            voters: d.members.iter().map(NodeId::id_hash).collect(),
            gate: Gate { group: Arc::from(d.group.as_str()), slot: Arc::clone(slot), epoch: d.epoch, kind },
            carry: None,
        }
    }

    /// Whether this proposal's commit carries a certificate: a genesis, a retirement, a migration's completion or
    /// a dropped predecessor.
    fn certified(&self, slot: &str) -> bool {
        matches!(self.gate.kind, GateKind::Genesis(_) | GateKind::Retire)
            || crate::agent::electorate::parse_carried_slot(slot).is_some()
            || crate::agent::electorate::parse_drop_slot(slot).is_some()
    }

    /// Whether a refusal's sender may move this proposal: a member of its electorate (round 2, finding 5).
    fn sent_by_member(&self, sender: &NodeId) -> bool {
        self.voters.contains(&sender.id_hash())
    }
}

/// Why the proposer's P2 door refused, before anything was sent.
pub(crate) enum DoorRefusal {
    NotGoverned(Option<Arc<str>>),
    NotAMember(Arc<str>),
    Mismatch { group: Option<Arc<str>>, detail: Arc<str> },
}

impl DoorRefusal {
    fn mismatch(group: Option<&Arc<str>>, detail: &str) -> Self {
        Self::Mismatch { group: group.cloned(), detail: Arc::from(detail) }
    }
    fn into_result(self, slot: Arc<str>) -> ConsensusResult {
        match self {
            Self::NotGoverned(group) => ConsensusResult::ElectorateNotGoverned { slot, group },
            Self::NotAMember(group) => ConsensusResult::NotAMember { slot, group },
            Self::Mismatch { group, detail } => ConsensusResult::ElectorateMismatch { slot, group, detail },
        }
    }
}

static ROSTER_MISMATCHES: std::sync::atomic::AtomicU64 = std::sync::atomic::AtomicU64::new(0);

/// Proposals refused because an electorate group's roster differed from its members — a member that joined
/// or left an electorate whose membership is frozen (P2's tripwire).
pub fn electorate_roster_mismatches() -> u64 {
    ROSTER_MISMATCHES.load(std::sync::atomic::Ordering::Relaxed)
}

fn note_roster_mismatch(slot: &str, group: &str, epoch: u64) {
    ROSTER_MISMATCHES.fetch_add(1, std::sync::atomic::Ordering::Relaxed);
    #[cfg(feature = "metrics")]
    metrics::counter!("mycelium_electorate_roster_mismatch_total").increment(1);
    tracing::warn!(slot, group, epoch, "electorate: the group roster differs from its electorate; not proposing \
        (membership is fixed at genesis; changing who decides is a migration)");
}

static WAITING_REFUSALS: std::sync::atomic::AtomicU64 = std::sync::atomic::AtomicU64::new(0);

/// Proposals an acceptor refused because a migration is not visible to it yet: a successor whose predecessors'
/// retirements have not arrived, or a retirement naming a successor that does not (yet) name the retiree.
pub fn electorate_waiting_refusals() -> u64 {
    WAITING_REFUSALS.load(std::sync::atomic::Ordering::Relaxed)
}

fn note_waiting(slot: &str, why: &str) {
    WAITING_REFUSALS.fetch_add(1, std::sync::atomic::Ordering::Relaxed);
    #[cfg(feature = "metrics")]
    metrics::counter!("mycelium_electorate_waiting_refusals_total").increment(1);
    tracing::debug!(slot, why, "electorate: refusing a proposal while a migration is not visible here (fail closed)");
}

/// `ElectorateStale` for a proposal a member of its electorate refused for another epoch.
fn stale_result(slot: Arc<str>, scope: &SignalScope, tag: Option<&ElectorateTag>, seen: u64) -> ConsensusResult {
    let group = match scope {
        SignalScope::Group(g) => Arc::clone(g),
        SignalScope::Groups(gs) => gs.first().cloned().unwrap_or_else(|| Arc::from("")),
        _ => Arc::from(""),
    };
    ConsensusResult::ElectorateStale { slot, group, epoch: tag.map_or(0, |t| t.epoch), seen_epoch: seen }
}

/// `ElectorateMismatch` for a claim this node's own gate refused after the door: the genesis attempt was overtaken,
/// the electorate this proposal named was superseded here, or the group was closed here (its retirement promised),
/// while the proposal ran.
fn gate_refused(slot: Arc<str>, tag: Option<&ElectorateTag>) -> ConsensusResult {
    let detail = match tag.map(|t| t.gate.kind) {
        Some(GateKind::Genesis(e)) => format!("genesis attempt {e} was overtaken here: this node adopted an electorate or touched a later attempt"),
        _ => "the group was closed here while this proposal ran — a member promised its retirement — or the electorate \
              this proposal named is no longer the one held here".to_string(),
    };
    ConsensusResult::ElectorateMismatch { slot, group: tag.map(|t| Arc::clone(&t.gate.group)), detail: Arc::from(detail.as_str()) }
}

/// The voters a proposal counts: an electorate group's roster as it stood when the proposal began,
/// narrowed by a declared trust slice when both apply (P2's tension (b): the electorate is named by the
/// group; a trust slice stays available beneath it). Neither ⇒ no filter.
pub(crate) fn electorate_vote_filter(trust: Option<AHashSet<u64>>, roster: Option<AHashSet<u64>>) -> Option<AHashSet<u64>> {
    match (trust, roster) {
        (Some(t), Some(r)) => Some(t.intersection(&r).copied().collect()),
        (None, Some(r)) => Some(r),
        (t, None) => t,
    }
}

/// Wire payload carried inside `Signal.payload` for all consensus messages.
///
/// Encoded with `serde_fixint`, as the rest of the wire format is; a variant's number is its place here. The bytes of each
/// are pinned in `tests/fixtures/wire/13.txt`, and the rule for changing them is [`WIRE_VERSION`](crate::framing::WIRE_VERSION)'s.
#[derive(Clone, Debug, serde::Serialize, serde::Deserialize)]
pub(crate) enum ConsensusMsg {
    /// A refusal that names the ballot this acceptor has seen, and nothing else. Sent beside
    /// [`PromiseTerm`](Self::PromiseTerm) when a proposal is refused.
    Nack {
        slot:        Arc<str>,
        seen_ballot: u64,
    },
    /// A voter's vote, **bound to the value it voted for** — the only vote there is. It carries the
    /// voter's `LocalityPath`, from which the proposer evaluates a Hard topology gate; a voter with no configured
    /// locality sends `None`, and its vote counts toward quorum but adds no topology diversity.
    ///
    /// ## Why it names the value
    ///
    /// A vote that names a `(slot, ballot)` and a voter does not say what was accepted. Ballots are drawn from a shared
    /// KV key (`read_ballot + 1`), so concurrent proposers pick the *same* ballot by construction, and a plain group's
    /// votes go to the group's scope — a **broadcast**, not a unicast to the proposer.
    ///
    /// Put together: A proposes `v_A` at ballot 1, B proposes `v_B` at ballot 1, C votes once for
    /// whichever it saw first, and **both A and B would count C's vote**. Each reaches quorum. Each
    /// commits a different value at the same ballot — a single-decree safety violation.
    ///
    /// The acceptor refuses to *accept* two values at one ballot (`may_cast_vote`), and that is not enough: it stops C
    /// voting twice, not the counting. Nor does the NACK C sends the second proposer — a proposer only acts on
    /// `seen_ballot > ballot`, and this NACK carries an *equal* ballot.
    ///
    /// `value_digest` closes it: a vote is evidence for **one** value, and a proposer counts only
    /// evidence for the value it proposed.
    VoteForValue {
        slot:         Arc<str>,
        ballot:       u64,
        voter:        NodeId,
        /// SHA-256 over the exact value bytes this voter accepted.
        value_digest: [u8; 32],
        locality:     Option<LocalityPath>,
        /// The process of the proposer that asked for it (`mycelium_core::process`; the proposal's
        /// [`Signal::process`](crate::signal::Signal::process)), and the only one that counts it. A vote to a group's scope names nobody in its
        /// header, so it says so here.
        asked_by:     u64,
    },
    /// **Phase 1: ask before proposing.** A proposer asks the scope's acceptors to *promise*
    /// `ballot` and to report what they have already accepted, and proposes only once a quorum has
    /// promised — carrying the highest-ballot value any of them reported.
    ///
    /// ## Why there is a phase 1
    ///
    /// A strictly higher ballot is never refused, so a proposer that learned of an accepted value only from a refusal
    /// could overwrite it: A chooses `v1` at ballot 1 with `{A, 1, 2}` while B, which has not yet seen A's
    /// COMMIT, chooses `v2` at ballot 2 with `{B, 2, 3}` — two values for one slot on a stable
    /// roster, the only guard being B's local view of the committed key (2026-10-08 review).
    /// A promise quorum intersects every accept quorum, so the value a quorum accepted is reported
    /// to every later proposer before it may propose anything.
    ///
    /// Ballots come from a shared KV key, so two proposers can draw the same one. An acceptor
    /// therefore promises a ballot to **one** proposer and refuses another's accept at that ballot,
    /// which keeps *one value per ballot* — the property the adoption rule depends on.
    PrepareTerm {
        slot:     Arc<str>,
        ballot:   u64,
        proposer: NodeId,
    },
    /// An acceptor's answer to a phase 1 it granted: it will refuse any lower ballot and any other proposer at `ballot`,
    /// and it reports what it holds, **flagged** as an envelope or a bare value, so the proposer can adopt the envelope
    /// whole (its window included) or wrap a bare value.
    PrepareAckTerm {
        slot:                 Arc<str>,
        ballot:               u64,
        voter:                NodeId,
        /// The ballot `accepted_digest` was accepted at; `0` when nothing is accepted.
        accepted_ballot:      u64,
        /// Digest of the accepted value — present whenever something is accepted, including after
        /// a restart, when the value itself is not known.
        accepted_digest:      Option<[u8; 32]>,
        /// The accepted value, when this acceptor still has it.
        accepted:             Option<Bytes>,
        accepted_is_envelope: bool,
        /// Digest of the live committed **value** (not envelope) on this acceptor, if any — a digest, because the
        /// proposer only asks whether it is its own value, and a full value here would double the reply for a large slot.
        committed_digest:     Option<[u8; 32]>,
        /// As in [`VoteForValue`](Self::VoteForValue): inside the signature, so that a relay cannot keep a promise for the proposer's next process.
        asked_by:             u64,
        /// This acceptor's wall clock, in milliseconds since 1970: what the proposer holds its own against before it proposes a term
        /// ([`ConsensusResult::ClockApart`](crate::consensus::ConsensusResult::ClockApart)). Every answer has it; bytes without it are no answer.
        at_ms:                u64,
    },
    /// Phase 2 with the decision envelope (`consensus_life::Envelope`) as the value.
    ProposeTerm {
        slot:     Arc<str>,
        ballot:   u64,
        envelope: Bytes,
        proposer: NodeId,
    },
    /// A refusal that **reports what this acceptor holds**, flagged as [`PrepareAckTerm`](Self::PrepareAckTerm) flags it,
    /// so a proposer moving to a higher ballot can adopt the value with the highest accepted ballot instead of retrying
    /// with its own. A hint that moves a proposer up: what keeps a chosen value is phase 1.
    PromiseTerm {
        slot:                 Arc<str>,
        /// The ballot this acceptor has seen — the same field [`Nack`](Self::Nack) carries.
        seen_ballot:          u64,
        /// The ballot at which `accepted` was accepted, or `0` when nothing is accepted.
        accepted_ballot:      u64,
        accepted:             Option<Bytes>,
        accepted_is_envelope: bool,
    },
    /// **The whole decision**: a learner writes the decision record from it, so it never holds a
    /// decision without its window (design §3).
    CommitTerm {
        slot:     Arc<str>,
        ballot:   u64,
        envelope: Bytes,
    },
    /// [`PrepareTerm`](Self::PrepareTerm) for a slot on an **electorate group** (P2), naming the proposer's
    /// electorate: its `epoch` and `electorate` digest (`ElectorateDecl::digest`; zero for a genesis,
    /// epoch 0). An acceptor answers only when both are its own; otherwise it refuses with
    /// [`StaleElectorate`](Self::StaleElectorate).
    /// Answered as [`PrepareTerm`](Self::PrepareTerm) is: [`PrepareAckTerm`](Self::PrepareAckTerm),
    /// [`PromiseTerm`](Self::PromiseTerm).
    PrepareIn {
        slot:       Arc<str>,
        ballot:     u64,
        proposer:   NodeId,
        epoch:      u64,
        electorate: [u8; 32],
    },
    /// [`ProposeTerm`](Self::ProposeTerm) — the decision envelope — for a slot on an electorate group,
    /// naming the proposer's electorate as [`PrepareIn`](Self::PrepareIn) does.
    ProposeIn {
        slot:       Arc<str>,
        ballot:     u64,
        envelope:   Bytes,
        proposer:   NodeId,
        epoch:      u64,
        electorate: [u8; 32],
    },
    /// An acceptor's refusal of a proposal whose electorate is not its own — the epoch and digest it
    /// holds (or the next epoch under the same digest, when it has closed the group for its retirement and
    /// so answers it no more). Sent under `NACK`.
    StaleElectorate {
        slot:       Arc<str>,
        voter:      NodeId,
        epoch:      u64,
        electorate: [u8; 32],
    },
    /// A successor member's request to a member of a **retired** electorate group for one page of its
    /// **manifest** — every slot it holds acceptor state for in `group`, from `after` on (migration step 2,
    /// `agent::migration`; design record §8.3). Answered only by a member of `group`, only when `group`'s
    /// retirement to `successor` verifies there and `proposer` is a member of `successor`; the member closes `group`
    /// for good (through its gate, after any ordinary claim in flight) and puts the retirement on stable storage
    /// before it answers. Read-only: it promises nothing. Sent under `PROPOSE`, to each member individually.
    CarryManifestRequest {
        group:     Arc<str>,
        successor: Arc<str>,
        proposer:  NodeId,
        /// The last slot of the previous page; `None` for the first.
        after:     Option<Arc<str>>,
        nonce:     u64,
    },
    /// A successor's **carry ballot** (migration step 3): [`PrepareIn`](Self::PrepareIn) naming the retired
    /// `predecessor` the value is carried from, so an acceptor can admit it once that predecessor's retirement to the
    /// group is visible — before the completion, which an ordinary `PrepareIn` waits for. Answered like `PrepareIn`.
    CarryPrepare {
        slot:        Arc<str>,
        ballot:      u64,
        proposer:    NodeId,
        epoch:       u64,
        electorate:  [u8; 32],
        predecessor: Arc<str>,
    },
    /// [`ProposeIn`](Self::ProposeIn) for a carry ballot, naming the predecessor as [`CarryPrepare`](Self::CarryPrepare)
    /// does. Answered like `ProposeIn`.
    CarryPropose {
        slot:        Arc<str>,
        ballot:      u64,
        envelope:    Bytes,
        proposer:    NodeId,
        epoch:       u64,
        electorate:  [u8; 32],
        predecessor: Arc<str>,
    },
    /// One page of a retired member's manifest, answering [`CarryManifestRequest`](Self::CarryManifestRequest):
    /// at most [`MANIFEST_PAGE_ENTRIES`] entries and about [`MANIFEST_PAGE_BYTES`] bytes, in slot order; `done`
    /// when nothing follows. Under `VOTE`, to the proposer.
    CarryManifestPage {
        group:     Arc<str>,
        successor: Arc<str>,
        voter:     NodeId,
        after:     Option<Arc<str>>,
        nonce:     u64,
        entries:   Vec<ManifestEntry>,
        done:      bool,
    },
    /// [`CarryPrepare`](Self::CarryPrepare) from a carrier that decides over **where each reported acceptance was
    /// made** (critique plan CR30): the same promise is asked, and it is answered with
    /// [`PrepareAckTagged`](Self::PrepareAckTagged). Sent by a carrier with
    /// `GossipConfig::consensus_record_acceptance_group`; one without sends `CarryPrepare`.
    CarryPrepareTagged {
        slot:        Arc<str>,
        ballot:      u64,
        proposer:    NodeId,
        epoch:       u64,
        electorate:  [u8; 32],
        predecessor: Arc<str>,
    },
    /// [`PrepareAckTerm`](Self::PrepareAckTerm) answering a [`CarryPrepareTagged`](Self::CarryPrepareTagged): the
    /// same promise and the same report — **whatever this acceptor holds, unfiltered** — with `made_in`, where the
    /// reported acceptance was made as far as this acceptor knows ([`MadeIn`]). The carrier, which sees the whole
    /// promise quorum, decides what to hear ([`carry_hears`]).
    PrepareAckTagged {
        slot:                 Arc<str>,
        ballot:               u64,
        voter:                NodeId,
        accepted_ballot:      u64,
        accepted_digest:      Option<[u8; 32]>,
        accepted:             Option<Bytes>,
        accepted_is_envelope: bool,
        committed_digest:     Option<[u8; 32]>,
        made_in:              MadeIn,
        /// As in [`PrepareAckTerm`](Self::PrepareAckTerm).
        asked_by:             u64,
    },
}

/// One slot of a retired member's manifest: its acceptor state for the slot in the retired group (migration
/// step 2). The value is inline up to [`MANIFEST_INLINE_CAP`]; above it, or after a restart that kept only the
/// digest, `accepted_value` is `None` and the completer resolves the digest from a decision record it holds.
#[derive(Clone, Debug, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
pub(crate) struct ManifestEntry {
    pub(crate) slot:                 Arc<str>,
    /// Whether the reporter's memory tags the slot with the retired group. An untagged slot (claimed by a 2.32.0
    /// node, or outside any electorate) is reported too — over-reporting is safe — and the completer skips it when
    /// the slot is not the successor's to decide at all.
    pub(crate) tagged:               bool,
    pub(crate) promised:             u64,
    pub(crate) promised_to:          Option<u64>,
    pub(crate) accepted_ballot:      u64,
    pub(crate) accepted_digest:      Option<[u8; 32]>,
    pub(crate) accepted_value:       Option<Bytes>,
    /// Whether `accepted_value` (or the digest) is a decision envelope (row A) or a legacy value.
    pub(crate) accepted_is_envelope: bool,
}

/// The most entries one manifest page carries.
pub(crate) const MANIFEST_PAGE_ENTRIES: usize = 256;
/// The bytes of values after which a manifest page is cut (well under the frame cap, `framing::MAX_FRAME_BYTES`).
pub(crate) const MANIFEST_PAGE_BYTES: usize = 2 * 1024 * 1024;
/// The largest accepted value a manifest entry carries inline; a larger one travels by digest.
pub(crate) const MANIFEST_INLINE_CAP: usize = 1024 * 1024;

/// Releases an ordinary claim's in-flight registration on its group's gate key when the claim is done.
struct InFlight<'a> {
    fences: &'a papaya::HashMap<Arc<str>, FenceState>,
    group:  &'a Arc<str>,
}

impl Drop for InFlight<'_> {
    fn drop(&mut self) {
        self.fences.pin().compute(Arc::clone(self.group), |cur| {
            let s = cur.map(|(_, v)| *v).unwrap_or_default();
            papaya::Operation::<FenceState, ()>::Insert(FenceState { inflight: s.inflight.saturating_sub(1), ..s })
        });
    }
}

/// Two digests combined — the key a refused record and its certificate are remembered under.
fn xor_digests(a: &[u8; 32], b: &[u8; 32]) -> [u8; 32] {
    let mut out = *a;
    for (o, x) in out.iter_mut().zip(b.iter()) { *o ^= *x; }
    out
}

/// SHA-256 of a proposal's value — what a [`VoteForValue`](ConsensusMsg::VoteForValue) commits its
/// voter to, and what a proposer checks its votes against.
pub(crate) fn value_digest(value: &Bytes) -> [u8; 32] {
    use sha2::{Digest, Sha256};
    let mut h = Sha256::new();
    h.update(value);
    h.finalize().into()
}

/// Cancels the consensus listener task on drop.
///
/// Obtain from [`ConsensusHandle::start_consensus_listener`](crate::ConsensusHandle::start_consensus_listener).
/// The task also exits when the agent shuts down even if this handle is live.
pub struct ConsensusListenerHandle {
    pub(crate) _cancel: oneshot::Sender<()>,
    /// Stops the acceptor collector started beside the listener (row A, C2).
    pub(crate) _cancel_collector: oneshot::Sender<()>,
}

/// Well-known signal kind strings for consensus messages.
pub mod consensus_kind {
    /// The proposer's messages: phase 1's request for promises and phase 2's proposal (the candidate value).
    pub const PROPOSE: &str = "consensus.propose";
    /// The acceptor's answers: phase 1's promise (to the proposer) and phase 2's votes.
    pub const VOTE:    &str = "consensus.vote";
    /// Phase 2: any node broadcasts that quorum has been reached.
    pub const COMMIT:  &str = "consensus.commit";
    /// Phase 1: voter rejects a stale ballot (higher already seen).
    pub const NACK:    &str = "consensus.nack";
}

/// KV key namespace prefixes used by the consensus layer.
pub mod consensus_ns {
    /// Durable committed values. Key: `consensus/committed/{slot}`.
    /// Written on commit; anti-entropy syncs to late joiners automatically.
    pub const COMMITTED: &str = "consensus/committed/";
    /// Highest ballot seen for a slot. Key: `consensus/ballot/{slot}`.
    /// Prevents stale commits from overwriting fresh ones.
    pub const BALLOT:    &str = "consensus/ballot/";
    /// Quorum trust slice declarations (optional, SCP §3.1 inspired).
    /// Key: `consensus/trust/{group}/{node_id}`. Value: bincode-encoded
    /// `Vec<NodeId>` of trusted peers.
    pub const TRUST:     &str = "consensus/trust/";
    /// The slot's **legacy** lease record. Key: `consensus/lease/{slot}`. Value: u64 LE milliseconds. Written at commit time
    /// from the decided envelope's term: a leased term writes its window (an adopted envelope keeps its original one,
    /// whatever this proposer's [`ConsensusConfig::committed_lease_secs`](crate::ConsensusConfig::committed_lease_secs)), a
    /// permanent term tombstones the key. A lock or leadership release writes a lease of 0. `GET /consensus/{slot}` reports it
    /// as `lease_ms`; **no reader decides by it**: whether a decision is live is read from its record under `consensus/life/`.
    pub const LEASE:     &str = "consensus/lease/";
    /// The ballot a slot's most recent commit was decided at. Key: `consensus/decided/{slot}`,
    /// value `u64` LE. A ballot at or below it belongs to a finished decision: acceptors refuse
    /// it, and a proposer reopening an expired leased slot ignores acceptances at or below it.
    pub const DECIDED:   &str = "consensus/decided/";
}

// ── Lease helpers ─────────────────────────────────────────────────────────────

/// The legacy lease record, `u64` LE ms: written, and reported by `GET /consensus/{slot}`; no reader decides by it.
pub(crate) fn encode_lease_ms(ms: u64) -> Bytes {
    Bytes::copy_from_slice(&ms.to_le_bytes())
}

/// `None` on malformed bytes.
#[cfg(any(feature = "gateway", test))]
pub(crate) fn decode_lease_ms(bytes: &Bytes) -> Option<u64> {
    (bytes.len() >= 8).then(|| u64::from_le_bytes(bytes[..8].try_into().unwrap_or([0u8; 8])))
}

/// Returns the **live** committed value for `slot`, or `None` — see [`live_decision`].
pub(crate) fn live_committed_value(kv: &crate::store::KvState, slot: &str) -> Option<Bytes> {
    live_decision(kv, slot).map(|d| d.value)
}

/// A slot's live decision, as [`live_decision`] reads it.
pub(crate) struct LiveDecision {
    pub(crate) value:         Bytes,
    /// Its fencing token.
    pub(crate) token:         u64,
    /// The end of its lease on the wall clock every reader judges it by; `None`: permanent.
    pub(crate) expires_at_ms: Option<u64>,
}

/// **A slot's live decision, as this node reads it** (`docs/design/lock-lifecycle.md` §2.3): the decision record with the highest
/// ballot this node holds decides it — live unless a release marker names it or its lease is past on **this node's wall
/// clock**. A slot whose record is not here is **unknown**, whatever else is: the committed key arrives as a write of its
/// own and says neither which decision it is nor when that ends (#1201's review; the reading of it that served nodes before
/// 2.32.0 took one with no lease key for permanent).
pub(crate) fn live_decision(kv: &crate::store::KvState, slot: &str) -> Option<LiveDecision> {
    match crate::consensus_life::read_slot(kv, slot, mycelium_core::sim_seam::wall_now_ms()) {
        crate::consensus_life::SlotView::Top(top) if !top.ended => {
            let (token, expires_at_ms) = (top.env.token, top.env.expires_at_ms());
            top.value.map(|value| LiveDecision { value, token, expires_at_ms })
        }
        _ => None,
    }
}

/// [`live_decision`], waited for up to 1 s: a proposal can hear that the slot is decided before the decision's record is
/// here. `told`: the digest of the value another member's acceptor named as decided ([`OwnClaimWatch::told`]). Then only that
/// decision is waited for, and a record of another value, an earlier holder's that came first, is not taken for it.
pub(crate) async fn live_decision_told(ctx: &TaskCtx, slot: &str, told: Option<[u8; 32]>) -> Option<LiveDecision> {
    const BUDGET_MS: u64 = 1000;
    const STEP_MS:   u64 = 25;
    let mut waited = 0;
    loop {
        if let Some(d) = live_decision(&ctx.kv_state, slot).filter(|d| told.is_none_or(|t| value_digest(&d.value) == t)) { return Some(d); }
        if waited >= BUDGET_MS { return None; }
        mycelium_core::sim_seam::sleep_ms("elect/converge", STEP_MS).await;
        waited += STEP_MS;
    }
}

/// Whether `slot`'s top decision is this node's own, of `value`, and its lease has run out: the caller won, too late to be told so
/// ([`ConsistencyError::ExpiredBeforeGrant`](crate::ConsistencyError::ExpiredBeforeGrant)). It is released then: by a clock that is behind this one it still holds.
pub(crate) fn won_too_late(ctx: &TaskCtx, slot: &str, value: &Bytes) -> bool {
    let now = mycelium_core::sim_seam::wall_now_ms();
    let crate::consensus_life::SlotView::Top(top) = crate::consensus_life::read_slot(&ctx.kv_state, slot, now) else { return false };
    let late = top.env.proposer == ctx.node_id && top.value.as_ref() == Some(value) && top.env.expires_at_ms().is_some_and(|end| now > end);
    if late { release_envelope_try(ctx, slot, &top.env); }
    late
}

/// The longest term a deadline is counted for: a caller can ask for `Duration::MAX`, and that instant cannot be computed.
const LEASE_TERM_MAX: Duration = Duration::from_secs(366 * 24 * 3600);

/// **The monotonic instant by which the holder of a leased decision must stop**, the one rule for a lock's guard, a leadership
/// and a log group's claim (`docs/wiki/dev/architecture/runtime-invariants.md`). It is the end of the lease that was
/// **decided**, `expires_at_ms`, as this node's wall clock has it now; and no later than `term` after `began`, the start of
/// the call that asked for it, when that is known. So it is never past the end its readers judge it by, by this node's clock.
/// `None`: permanent.
pub(crate) fn lease_deadline(began: Option<(std::time::Instant, Duration)>, expires_at_ms: Option<u64>) -> Option<std::time::Instant> {
    // The monotonic reading first: time that passes between the two readings shortens the answer.
    let now = mycelium_core::sim_seam::mono_instant();
    let left = Duration::from_millis(expires_at_ms?.saturating_sub(mycelium_core::sim_seam::wall_now_ms()));
    let by_record = now + left;
    Some(began.map_or(by_record, |(began, term)| by_record.min(began + term.min(LEASE_TERM_MAX))))
}

/// The digest of `slot`'s live decision's value — see [`ConsensusEngine::live_digest`].
pub(crate) fn live_digest(kv: &crate::store::KvState, slot: &str) -> Option<[u8; 32]> {
    match crate::consensus_life::read_slot(kv, slot, mycelium_core::sim_seam::wall_now_ms()) {
        crate::consensus_life::SlotView::Top(top) => (!top.ended).then_some(top.env.value_digest),
        crate::consensus_life::SlotView::Unknown | crate::consensus_life::SlotView::NoRecord => None,
    }
}

/// **The ballot at or below which `slot`'s latest decision is known to be over**: the top decision
/// record's ballot when it is released or its lease is past on this node's wall clock (design §2.3).
/// `None` when it is live or unknown here.
pub(crate) fn ended_at(kv: &crate::store::KvState, slot: &str) -> Option<u64> {
    match crate::consensus_life::read_slot(kv, slot, mycelium_core::sim_seam::wall_now_ms()) {
        crate::consensus_life::SlotView::Top(top) if top.ended => Some(top.ballot),
        _ => None,
    }
}

/// **Release the decision `env` names** (design §5): writes its release marker — the only thing that
/// ends it — and, while this node still reads `env` as the slot's live decision, a lease of 0 in
/// `consensus/lease/{slot}`, which `GET /consensus/{slot}` reports.
/// It names no ballot and tombstones nothing; a marker ends only the decision whose lineage, proposer
/// and value it names, so it can never end another (a stale guard's release writes a marker no reader
/// of a newer decision consults). Returns the applied updates for the caller to hand to the WAL.
pub(crate) fn release_envelope(ctx: &TaskCtx, slot: &str, env: &crate::consensus_life::Envelope) -> Vec<GossipUpdate> {
    let mut out = Vec::new();
    let marker_key = crate::consensus_life::marker_key(slot, env.lineage, &env.proposer);
    // #1133 step 1: the split detector remembers the marker, so a split pending on it resolves even once it is collected.
    ctx.split_decisions.note_local_marker(&marker_key, env);
    let marker = make_gossip_update(
        &ctx.node_id, ctx.default_ttl,
        Arc::from(marker_key.as_str()),
        crate::consensus_life::encode_marker(env), false, &ctx.hlc,
    );
    // The legacy form only for the decision this node still reads as live — a stale release must not
    // end a newer holder for older readers either.
    let still_top = matches!(
        crate::consensus_life::read_slot(&ctx.kv_state, slot, mycelium_core::sim_seam::wall_now_ms()),
        crate::consensus_life::SlotView::Top(t) if !t.ended && t.env.identity() == env.identity()
    );
    out.push(marker);
    if still_top {
        out.push(make_gossip_update(
            &ctx.node_id, ctx.default_ttl,
            Arc::from(format!("{}{}", consensus_ns::LEASE, slot).as_str()),
            encode_lease_ms(0), false, &ctx.hlc,
        ));
    }
    let tls = ctx.tls.get().map(std::sync::Arc::as_ref);
    for upd in &out {
        apply_and_notify(&ctx.kv_state, upd);
        mycelium_core::ops::count_local_write(upd.is_tombstone);
        dispatch_gossip_try_send(
            &ctx.gossip_txs, make_kv_wire_msg(upd.clone(), ctx.node_id.id_hash(), tls),
            ctx.node_id.id_hash(), ForwardHint::All, &ctx.kv_state.dropped_frames,
        );
    }
    out
}

/// A lock's release from `Drop`: [`release_envelope`], handed to the WAL fire-and-forget — the lease
/// is the backstop if a crash loses it.
pub(crate) fn release_envelope_try(ctx: &TaskCtx, slot: &str, env: &crate::consensus_life::Envelope) {
    for upd in release_envelope(ctx, slot, env) {
        if let Some(wal) = ctx.wal.get() {
            wal.append_try(sync_entry_from(&upd));
        }
    }
}

/// **Step `value` down from `slot`** — `release_leadership`'s path (design §5). Releases iff this
/// node reads a live decision of `value` **originally proposed by this node**, and puts the release on
/// stable storage (`append_sync`) before answering `Released`.
pub(crate) async fn release_decision_durable(ctx: &TaskCtx, slot: &str, value: &Bytes) -> ReleaseOutcome {
    use crate::consensus_life::SlotView;
    let updates = match crate::consensus_life::read_slot(&ctx.kv_state, slot, mycelium_core::sim_seam::wall_now_ms()) {
        SlotView::Top(top) => {
            if top.ended || top.value.as_ref() != Some(value) || top.env.proposer != ctx.node_id {
                return ReleaseOutcome::Refused;
            }
            release_envelope(ctx, slot, &top.env)
        }
        SlotView::Unknown | SlotView::NoRecord => return ReleaseOutcome::Refused,
    };
    let Some(wal) = ctx.wal.get() else { return ReleaseOutcome::Released };
    for (i, upd) in updates.iter().enumerate() {
        if let Err(e) = wal.append_sync(sync_entry_from(upd)).await {
            // The log did not answer in time (#1152): the rest are its to write too, and are not waited for.
            if mycelium_core::persistence::wait_ran_out(&e).is_some() {
                updates[i + 1..].iter().for_each(|u| { wal.append_sync_unawaited(sync_entry_from(u)); });
            }
            tracing::error!(slot = %slot, error = %e, "consensus: a release was not established on this node's stable storage");
            return ReleaseOutcome::Unrecorded;
        }
    }
    ReleaseOutcome::Released
}

/// What is known of a record this node asked its log to sync.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Synced {
    /// Synced, or there is no log here to ask.
    Yes,
    /// The log had not answered when the wait for it ran out (#1152); `handed`: every record of the set is in its queue, so
    /// it may still write them all. `false`: at least one found no room and is in no queue.
    Unknown { handed: bool },
    /// The log answered that it did not.
    Failed,
}

impl Synced {
    /// Whether the record is on stable storage: an unknown is not.
    fn established(self) -> bool {
        self == Synced::Yes
    }
}

/// What [`release_decision_durable`] did.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum ReleaseOutcome {
    /// Released, and on stable storage (or no persistence is configured).
    Released,
    /// Nothing was written: this node does not read a live decision of the value that it proposed.
    Refused,
    /// Applied and gossiped, but the WAL did not acknowledge it: a crash may restore the leadership
    /// on this node (the gateway answers 500 `release_unrecorded`, not 404).
    Unrecorded,
}

// ── Helpers ───────────────────────────────────────────────────────────────────

/// Counts how many distinct segment values appear at `depth` across `voters`.
/// Voters whose locality is `None`, or whose path is shorter than `depth + 1`,
/// contribute zero. Order-independent and unbiased.
pub(crate) fn distinct_domains_at_depth(
    voters: &AHashMap<NodeId, Option<LocalityPath>>,
    depth: usize,
) -> usize {
    let mut seen: AHashSet<&str> = AHashSet::new();
    for loc in voters.values().flatten() {
        if let Some(seg) = loc.value_at(depth) {
            seen.insert(seg.as_ref());
        }
    }
    seen.len()
}

/// Returns whether a Hard topology policy is satisfied by the current voter
/// set. Soft and policy-less calls always pass. The returned `usize` is the
/// current `distinct_domains` count — useful for populating
/// `ConsensusResult::TopologyUnsatisfied`.
pub(crate) fn evaluate_topology_gate(
    voters: &AHashMap<NodeId, Option<LocalityPath>>,
    policy: &GroupTopologyPolicy,
) -> (bool, usize) {
    if policy.enforcement != TopologyEnforcement::Hard {
        return (true, 0);
    }
    let Some(depth) = policy.spread_depth else {
        // Hard with no spread_depth is invalid config; validate() rejects this
        // at startup. Treat as pass to avoid stalling production after a
        // hot-reload bug.
        return (true, 0);
    };
    let distinct = distinct_domains_at_depth(voters, depth);
    (distinct >= policy.spread_min_distinct, distinct)
}

/// Context for mid-ballot opaque-member recomputation.
///
/// Injected by `group_propose` / `cluster_propose` at the signal-mesh call site so
/// `propose` does not read `KvState` directly — the opacity query strategy is an
/// injected dependency, not a consensus-engine concern.
pub(crate) struct OpaqueRecompute {
    /// Total group/system member count at proposal time (before opacity exclusions).
    pub(crate) total_members: usize,
    /// Operator-configured quorum size (0 = auto-majority from active count).
    pub(crate) config_quorum: usize,
    /// Callback that returns the current number of opaque members on each call.
    pub(crate) count_opaque:  Arc<dyn Fn() -> usize + Send + Sync>,
}

// ── ConsensusEngine ──────────────────────────────────────────────────────────
//
// Shared context for both the voter/listener task and the proposer.
// Constructed by GossipAgent::start_consensus_listener and
// ConsensusHandle::group_propose / cluster_propose, then either spawned
// (spawn_listener) or driven directly (propose).

/// Bundles the Arc fields needed for consensus tasks.
///
/// Replaces the former `ConsensusListenerCtx` that was private to `agent.rs`.
/// Infrastructure fields are shared via `Arc<TaskCtx>` to avoid cloning them
/// individually at each spawn site.
pub(crate) struct ConsensusEngine {
    pub(crate) task_ctx:            Arc<TaskCtx>,
    /// When `true`, this node silently abstains from voting while any pheromone
    /// trail under `sys/load/{node_id}/` shows `is_opaque: true`.
    pub(crate) abstain_when_opaque: bool,
    /// When `true`, the proposer filters incoming votes against its declared
    /// trust slice for the group (`consensus/trust/{group}/{node_id}`).
    pub(crate) use_trust_slices:    bool,
    pub(crate) max_abstain_ballots: u32,
    /// This node's locality, captured at engine-construction time from
    /// `GossipConfig::locality_path`. Used by the voter task to populate
    /// `VoteForValue`. `None` when the node has no configured locality.
    pub(crate) self_locality:       Option<LocalityPath>,
    /// Per-group topology policy for the proposer side. `None` means no
    /// policy: ballots commit on quorum without a diversity check.
    /// `Some(Soft)` policies still skip the gate — they affect fan-out
    /// scoring only. `Some(Hard)` enables the topology gate in `propose`.
    pub(crate) topology_policy:     Option<GroupTopologyPolicy>,
}

impl ConsensusEngine {
    // ── KV helpers ───────────────────────────────────────────────────────────
    //
    // ConsensusEngine writes directly to the KV substrate (`apply_and_notify`,
    // `dispatch_gossip_*`, `make_gossip_update`) for its own `consensus/ballot/*`
    // and `consensus/committed/*` namespace. This is intentional, not a layer violation:
    //
    // 1. `GossipAgent::set` cannot be used here — it would create a reference cycle
    //    (`ConsensusEngine` → `GossipAgent` → task handles → `ConsensusEngine`),
    //    so `ConsensusEngine` receives only `Arc<TaskCtx>` with no agent back-reference.
    //
    // 2. Ownership of `consensus/*` is analogous to the opacity governor owning
    //    `sys/load/*`: the module writes directly to its documented KV prefix because
    //    the data is architectural state, not user data.
    //
    // 3. Consensus uses exactly the same KV primitives (`make_gossip_update` +
    //    `apply_and_notify`) that every other subsystem uses — no additional coupling
    //    to the transport layer is introduced.

    fn get(&self, key: &str) -> Option<Bytes> {
        self.task_ctx.kv_state.store.pin().get(key).and_then(|e| e.data.clone())
    }

    /// The slot's shared ballot key (`consensus/ballot/{slot}`), as this node holds it — read by every
    /// ballot draw. Any member writes it, so it gets the floor's tripwire too
    /// ([`note_implausible`](Self::note_implausible)): a ballot key at `u64::MAX` exhausts the slot
    /// as surely as a floor there (the adversarial review of #591, finding 3). Nothing about what is
    /// returned changes.
    fn read_ballot(&self, ballot_key: &str) -> u64 {
        let ballot = self.get(ballot_key).map(|b| decode_ballot(&b)).unwrap_or(0);
        if ballot > DECIDED_FLOOR_ANOMALY_MARGIN
            && let Some(slot) = ballot_key.strip_prefix(consensus_ns::BALLOT)
        {
            self.note_implausible(slot, ballot, "ballot key");
        }
        ballot
    }

    /// The **digest** of the slot's live decision, for every refusal (row A): a live decision whose
    /// large value has not arrived yet is still a live decision (review D7), so the engine compares
    /// digests, never "is a value here".
    fn live_digest(&self, slot: &str) -> Option<[u8; 32]> {
        live_digest(&self.task_ctx.kv_state, slot)
    }

    /// Applies a KV update from within a consensus task (`try_send` gossip; dropped frames recovered
    /// by anti-entropy), returning the applied update so the caller can WAL-append the
    /// exact entry — apply to the store first, then hand the record to the WAL, never the reverse.
    pub(crate) fn kv_set_returning(&self, key: String, value: Bytes) -> GossipUpdate {
        let tc  = &self.task_ctx;
        let upd = make_gossip_update(&tc.node_id, tc.default_ttl, Arc::from(key.as_str()), value, false, &tc.hlc);
        apply_and_notify(&tc.kv_state, &upd);
        mycelium_core::ops::count_local_write(false);
        let tls = tc.tls.get().map(std::sync::Arc::as_ref);
        let msg = make_kv_wire_msg(upd.clone(), tc.node_id.id_hash(), tls);
        dispatch_gossip_try_send(
            &tc.gossip_txs, msg,
            tc.node_id.id_hash(), ForwardHint::All, &tc.kv_state.dropped_frames,
        );
        upd
    }

    /// The ballot this slot's most recent commit was decided at, as this node knows it; `0` when
    /// none — see [`consensus_ns::DECIDED`].
    ///
    /// Every reader of the floor comes through here — the acceptor's prepare and vote, the
    /// proposer's ballot draw and phase-1 collection, the commit path, `record_decided` — so this is
    /// where the floor's tripwire sits ([`note_implausible`](Self::note_implausible)).
    /// It changes nothing about what is returned or refused.
    fn decided_floor(&self, slot: &str) -> u64 {
        let floor = self.get(&format!("{}{}", consensus_ns::DECIDED, slot)).map(|b| decode_ballot(&b)).unwrap_or(0);
        // Cheap guard first: no floor at or below the margin can be implausible.
        if floor > DECIDED_FLOOR_ANOMALY_MARGIN {
            self.note_implausible(slot, floor, "decided floor");
        }
        floor
    }

    /// The ballot tripwire — **detection, not prevention**, in Layer III (core's apply path never
    /// learns consensus's conventions). `consensus/decided/{slot}` is written by whichever node
    /// commits and `consensus/ballot/{slot}` by any proposer or voter, so neither is self-owned and
    /// the `sys/` tripwire cannot cover them; but a member that writes `u64::MAX` into either makes the
    /// slot refuse every later ballot. A `value` (the floor or the ballot key, named by `what`) more
    /// than [`DECIDED_FLOOR_ANOMALY_MARGIN`] above the highest ballot this node has **itself**
    /// observed for the slot is counted once per slot (`SystemStats::consensus_decided_floor_anomalies`,
    /// `mycelium_consensus_decided_floor_anomalies_total`) and warned about once. The value is still
    /// obeyed.
    ///
    /// "Observed" is this node's acceptor memory — the ballot it promised (never below what it
    /// accepted) — and the ballots of verified COMMITs it processed
    /// ([`note_verified_ballot`](Self::note_verified_ballot)). **Not** the shared ballot key: a
    /// member writes that too, so measuring against it let a forger raise both keys together and pass
    /// uncounted (the adversarial review of #591, finding 3).
    ///
    /// Bounded: at most [`ANOMALY_SLOTS_CAP`] slots are remembered; an anomaly on a slot past the cap
    /// is counted on `decided_floor_anomalies_unrecorded` instead (each read, since it cannot be
    /// deduplicated), and still warned about.
    fn note_implausible(&self, slot: &str, value: u64, what: &str) {
        let promised = self.task_ctx.consensus_accepted.pin().get(slot).map(|s| s.promised).unwrap_or(0);
        let verified = self.task_ctx.consensus_verified_ballots.pin().get(slot).copied().unwrap_or(0);
        let observed = promised.max(verified);
        if !decided_floor_is_implausible(value, observed) {
            return;
        }
        let slots = self.task_ctx.decided_floor_anomaly_slots.pin();
        let first = if slots.contains(slot) {
            false
        } else if slots.len() >= ANOMALY_SLOTS_CAP {
            self.task_ctx.decided_floor_anomalies_unrecorded.fetch_add(1, std::sync::atomic::Ordering::Relaxed);
            true
        } else {
            slots.insert(Arc::from(slot))
        };
        if first {
            #[cfg(feature = "metrics")]
            metrics::counter!("mycelium_consensus_decided_floor_anomalies_total").increment(1);
            tracing::warn!(
                slot = %slot, value, observed, what,
                "consensus: the slot's {what} is far above every ballot this node has observed — a forged \
                 consensus/ entry? Obeyed as before; counted once per slot \
                 (see SystemStats::consensus_decided_floor_anomalies)"
            );
        }
    }

    /// Records the ballot of a verified consensus message this node processed (a COMMIT) as
    /// observed for its slot — the evidence [`note_implausible`](Self::note_implausible) measures a
    /// floor or ballot key against. Kept as the maximum; bounded at [`VERIFIED_BALLOTS_CAP`] slots
    /// (past it a new slot is not recorded, which can only make the tripwire more sensitive there).
    /// `compute` with a pure closure, so a CAS retry is harmless.
    fn note_verified_ballot(&self, slot: &Arc<str>, ballot: u64) {
        let map = self.task_ctx.consensus_verified_ballots.pin();
        if !map.contains_key(slot) && map.len() >= VERIFIED_BALLOTS_CAP {
            return;
        }
        map.compute(Arc::clone(slot), |existing| match existing {
            Some((_, &seen)) if seen >= ballot => papaya::Operation::Abort(()),
            _ => papaya::Operation::Insert(ballot),
        });
    }

    /// The ballot of `slot`'s top decision record when it has ended (design §2.3); `0` when none. A
    /// member can write a record too, so a ballot far above every one this node observed is counted by
    /// the floor's tripwire ([`note_implausible`](Self::note_implausible)) — detection only.
    fn ended(&self, slot: &str) -> u64 {
        let ended = ended_at(&self.task_ctx.kv_state, slot).unwrap_or(0);
        if ended > DECIDED_FLOOR_ANOMALY_MARGIN {
            self.note_implausible(slot, ended, "decision record's ballot");
        }
        ended
    }

    /// **Build this proposal's decision envelope** (design §2.1, §4): the term from the config — a
    /// lease's `expires_at_ms` on this node's **wall clock** now (Q1); the fencing token — `tick()`
    /// after observing the top record's token; the lineage — this proposal's first ballot, or, for a
    /// **renewal**, the lineage of this node's own live decision of the same value (Q2: only the
    /// original proposer renews).
    fn build_carry(&self, slot: &str, raw: &Bytes, lease_ms: Option<u64>, first_ballot: u64) -> Carry {
        use crate::consensus_life::{Envelope, SlotView, Term};
        let me = self.task_ctx.node_id.clone();
        let term = match lease_ms {
            Some(ms) => Term::Lease { ms, expires_at_ms: mycelium_core::sim_seam::wall_now_ms().saturating_add(ms) },
            None => Term::Permanent,
        };
        let view = crate::consensus_life::read_slot(&self.task_ctx.kv_state, slot, mycelium_core::sim_seam::wall_now_ms());
        let mut renewing = None;
        if let SlotView::Top(top) = &view {
            self.task_ctx.hlc.observe(top.env.token);
            if !top.ended && lease_ms.is_some() && top.value.as_ref() == Some(raw) && top.env.proposer == me {
                renewing = Some(top.env.lineage);
            }
        }
        let token = self.task_ctx.hlc.tick();
        let lineage = renewing.unwrap_or(first_ballot);
        let legacy_term = match term {
            Term::Lease { .. } => term,
            Term::Permanent => Term::Lease {
                ms: LEGACY_ADOPTION_LEASE_MS,
                expires_at_ms: mycelium_core::sim_seam::wall_now_ms().saturating_add(LEGACY_ADOPTION_LEASE_MS),
            },
        };
        Carry { own: Envelope::new(slot, raw.clone(), term, lineage, me, token), renewing, legacy_term }
    }

    /// The bound for [`ConsensusResult::ClockApart`], where this ballot would propose the envelope that this proposal built for its caller. `None`: another
    /// proposer's value, or its own once its acceptor has it, must go on as it is, whatever the clocks say; so must a migration's; an electorate is founded by all
    /// its members or not at all; and with `max_clock_drift_ms = 0` no clock is held against another.
    fn asks_clocks(&self, slot: &str, own: bool, end: &Ending, tag: Option<&ElectorateTag>) -> Option<u64> {
        let free = !own || end.claimed || tag.is_some_and(|t| t.carry.is_some() || t.certified(slot));
        (!free).then_some(self.task_ctx.config.max_clock_drift_ms).filter(|ms| *ms > 0)
    }

    /// Whether what `own` was given by this node's clock when the proposal began still fits it: the end of its term, and its token.
    fn clock_still_fits(&self, own: &crate::consensus_life::Envelope, began: &std::time::Instant, bound_ms: u64) -> Result<(), Arc<str>> {
        let now = mycelium_core::sim_seam::wall_now_ms();
        let token = mycelium_core::hlc::physical_ms(own.token);
        if token > now.saturating_add(bound_ms.saturating_mul(2)) {
            return Err(Arc::from(format!("this node's stamps are {} ms ahead of its clock, which ran ahead before: restart it", token - now)));
        }
        if let crate::consensus_life::Term::Lease { ms, expires_at_ms } = own.term {
            let built = expires_at_ms.saturating_sub(ms);
            let took = u64::try_from(mycelium_core::sim_seam::mono_elapsed(began).as_millis()).unwrap_or(u64::MAX);
            if built > now.saturating_add(bound_ms) || built.saturating_add(took).saturating_add(bound_ms) < now {
                return Err(Arc::from("this node's clock was set while the proposal was under way: propose again"));
            }
        }
        Ok(())
    }

    /// The ballot at or below which this node refuses `slot`'s prepares and accepts, and above which
    /// it draws: the decided floor, or an ended decision's ballot if that is higher (row A).
    fn floor(&self, slot: &str) -> u64 {
        self.decided_floor(slot).max(self.ended(slot))
    }

    /// Records that `slot` was decided at `ballot`, never lowering what is recorded — on stable
    /// storage (`persist_sync`): the floor is what makes acceptors refuse a ballot at or below a
    /// decision after a restart, so a floor a restart forgets is a decision a stale proposal can
    /// re-open. Returns whether it reached the WAL (`true` when nothing changed or nothing was
    /// promised).
    async fn record_decided(&self, slot: &str, ballot: u64) -> bool {
        if ballot <= self.decided_floor(slot) { return true; }
        let upd = self.decided_update(slot, ballot);
        self.persist_sync(slot, &upd, "decided ballot").await.established()
    }

    /// The decided-ballot record for `slot`, applied and gossiped; the caller hands it to the WAL.
    fn decided_update(&self, slot: &str, ballot: u64) -> GossipUpdate {
        self.kv_set_returning(format!("{}{}", consensus_ns::DECIDED, slot), encode_ballot(ballot))
    }

    /// Writes `ballot` to the slot's shared ballot key unless a higher one is already there, so
    /// proposers drawing their next ballot start above it. Handed to the WAL fire-and-forget
    /// (`append_try`): the key is a liveness aid — a proposer that restarts without it draws a
    /// ballot an acceptor's promise refuses, and moves up — so it is not worth an fsync per ballot.
    async fn raise_ballot(&self, ballot_key: &str, ballot: u64) {
        if ballot > self.read_ballot(ballot_key) {
            let upd = self.set_async(ballot_key, encode_ballot(ballot)).await;
            self.wal_try(&upd);
        }
    }

    /// Hands an applied update to the WAL fire-and-forget (`append_try`) — the ballot key's rung,
    /// from the proposer's `raise_ballot` and the voter's write alike (the voter's used to reach no
    /// WAL at all; the adversarial review of #585, F7).
    pub(crate) fn wal_try(&self, upd: &GossipUpdate) {
        if let Some(wal) = self.task_ctx.wal.get() {
            wal.append_try(sync_entry_from(upd));
        }
    }

    /// Writes this node's acceptor state for `slot` to its durable record — the promise and the
    /// acceptance together, read back from the shared memory so the record is never older than
    /// the change that prompted it.
    ///
    /// The listener and this node's proposer can both change a slot's state; each writes what it
    /// reads *after* its change, and re-reads after writing — if the state moved meanwhile, the
    /// newer one is written again, so the record cannot be left behind a vote or promise that has
    /// already left. Bounded: a slot changing faster than four writes is written as of the last.
    ///
    /// **On stable storage before this returns `true`** (`persist_sync`, a forced `fdatasync`):
    /// the record is what `prewarm_accepted` restores at the next start, and until 2.32.0 it was
    /// applied to the store and gossiped but never handed to the WAL, so a node that crashed after
    /// promising or voting restarted with no memory of it — `lib_tests::
    /// an_acceptors_record_survives_a_crash_without_a_snapshot`. Every caller refuses to let the
    /// promise or vote leave on `false`: an unrecorded acceptance is one a restart lets this node
    /// contradict. `true` when there is nothing to record or nothing was promised (no WAL).
    async fn persist_acceptor(&self, slot: &Arc<str>) -> bool {
        let key = accepted_key(&self.task_ctx.node_id, slot);
        let read = || self.task_ctx.consensus_accepted.pin().get(slot).map(|s| self.acceptor_record(s));
        let mut written: Option<GossipUpdate> = None;
        {
            // Serialised with every other writer of this node's acceptor records — the listener, the
            // proposer and the collector's shrink (row A, C2) — so each write carries the memory as it
            // is at that write, and a shrunk record cannot land after, and erase, a promise made since.
            let _records = self.task_ctx.acceptor_records.lock().unwrap_or_else(|e| e.into_inner());
            // A withheld slot's record is the merged one `acceptor_guard::repair_own_record` wrote under this lock;
            // an answer that passed the withheld check before the copy arrived writes nothing over it, and so is
            // not given (`false`: the record is not on stable storage, which is the truth).
            if crate::agent::acceptor_guard::withheld(&self.task_ctx, slot) { return false; }
            let mut current = read();
            for _ in 0..4 {
                let Some(bytes) = current else { break };
                written = Some(self.kv_set_returning(key.clone(), bytes.clone()));
                let after = read();
                if after.as_ref() == Some(&bytes) { break; }
                current = after;
            }
        }
        if written.is_some() && self.task_ctx.config.persistence.is_none() {
            crate::agent::acceptor_guard::note_votes_forgotten_at_restart(&self.task_ctx, slot);
        }
        match written {
            // An unknown is answered as a failure is: by not answering. The record may land later; a node that then
            // remembers a promise nobody heard refuses more than it must, never less.
            Some(upd) => self.persist_sync(slot, &upd, "acceptor record (promise, acceptance)").await.established(),
            None => true,
        }
    }

    /// **Collect acceptor state whose decision is over** (row A, C2: *mandate TTL applies to decisions
    /// too*; design §8). Returns how many slots were collected.
    ///
    /// The exact condition, per slot: this node's top decision record for it has **ended** at ballot
    /// `e` (released, or its lease past on this node's wall clock), and the acceptor promises nothing
    /// above `e` — re-checked inside the shrink's compare-and-set, so a promise to a ballot that may be
    /// in flight is never touched. The node first puts the top record (and its marker) on stable
    /// storage — a learner's copy is otherwise only gossip-durable — then **shrinks** its memory and its
    /// own durable acceptor record to `{promised: e}`: no proposer, no acceptance. The floor that refuses
    /// every ballot `≤ e` is therefore this node's **own** record, fsynced (`persist_acceptor`), never
    /// the shared `consensus/decided/` key, which last-writer-wins can regress (review finding 5).
    ///
    /// A permanent decision is never collected until released. Bounded per pass
    /// ([`ACCEPTOR_COLLECT_BUDGET`]), candidates sorted by slot and rotated by a seam-drawn offset so
    /// failing slots cannot starve the rest and a replay selects the same ones.
    pub(crate) async fn collect_finished(&self) -> usize {
        // Cheap filter first (review D3): a shrunk state (no acceptance) is never walked again, and
        // `ended_at` — a scan of the slot's records — runs only for the rotated window, at most
        // `ACCEPTOR_COLLECT_SCAN` slots a pass.
        let mut walk: Vec<(Arc<str>, u64)> = self.task_ctx.consensus_accepted.pin().iter()
            .filter(|(_, state)| state.accepted.is_some())
            .map(|(slot, state)| (Arc::clone(slot), state.promised))
            .collect();
        walk.sort_by(|a, b| a.0.cmp(&b.0));
        if !walk.is_empty() {
            let start = mycelium_core::sim_seam::rng_u64_below("consensus/collect", walk.len() as u64) as usize;
            walk.rotate_left(start);
        }
        let candidates: Vec<(Arc<str>, u64)> = walk.into_iter()
            .take(ACCEPTOR_COLLECT_SCAN)
            .filter_map(|(slot, promised)| {
                let ended = ended_at(&self.task_ctx.kv_state, &slot)?;
                (promised <= ended).then_some((slot, ended))
            })
            .take(ACCEPTOR_COLLECT_BUDGET)
            .collect();
        let mut collected = 0;
        for (slot, ended) in candidates {
            if !self.sync_top_record(&slot).await {
                continue;
            }
            if self.shrink_acceptor(&slot, ended) {
                if !self.persist_acceptor(&slot).await {
                    continue;
                }
                collected += 1;
            }
        }
        collected
    }

    /// Hands this node's top decision record for `slot`, and its release marker if it holds one, to
    /// the WAL with `append_sync` (review finding 5): collection must not rely on a record a crash
    /// could take back. `true` when nothing was promised (no WAL).
    async fn sync_top_record(&self, slot: &str) -> bool {
        let Some(wal) = self.task_ctx.wal.get() else { return true };
        let crate::consensus_life::SlotView::Top(top) =
            crate::consensus_life::read_slot(&self.task_ctx.kv_state, slot, mycelium_core::sim_seam::wall_now_ms())
        else { return false };
        let keys = [
            crate::consensus_life::sentinel_key(slot),
            crate::consensus_life::record_key(slot, top.ballot),
            crate::consensus_life::marker_key(slot, top.env.lineage, &top.env.proposer),
        ];
        for key in keys {
            let Some(entry) = self.task_ctx.kv_state.store.pin().get(key.as_str()).cloned() else { continue };
            let Some(value) = entry.data else { continue };
            let sync = crate::framing::SyncEntry {
                key: Arc::from(key.as_str()), value, timestamp: entry.timestamp, is_tombstone: false,
            };
            if wal.append_sync(sync).await.is_err() { return false; }
        }
        true
    }

    /// Shrinks `slot`'s acceptor memory to `{promised: ended}` if it still promises nothing above
    /// `ended` — a compare-and-set, retry-safe. `true` when it shrank; the caller then writes the
    /// durable record from memory (`persist_acceptor`, under `acceptor_records`), so whatever is in
    /// memory when the record is written — the shrunk state, or a promise made since — is what lands.
    fn shrink_acceptor(&self, slot: &Arc<str>, ended: u64) -> bool {
        let memory = self.task_ctx.consensus_accepted.pin();
        matches!(
            memory.compute(Arc::clone(slot), |entry| match entry {
                Some((_, state)) if state.promised <= ended && state.accepted.is_some() =>
                    papaya::Operation::Insert(AcceptorSlot {
                        promised: ended, promised_to: Some(FLOOR_SENTINEL), accepted: None, groups: state.groups.clone(),
                        made_in: MadeIn::Unknown,
                    }),
                _ => papaya::Operation::Abort(()),
            }),
            papaya::Compute::Updated { .. },
        )
    }

    /// [`shrink_acceptor`](Self::shrink_acceptor), for the re-check test.
    #[cfg(test)]
    pub(crate) fn shrink_acceptor_for_test(&self, slot: &Arc<str>, ended: u64) -> bool {
        self.shrink_acceptor(slot, ended)
    }

    /// **Collect decision records and markers** (design §8), on the collector's tick: for up to
    /// [`ACCEPTOR_COLLECT_BUDGET`] slots (sorted, seam-rotated), tombstone every decision record below
    /// the top (the tombstone sweep then removes them), content-addressed values no remaining record
    /// names, and **lease** markers whose expiry plus `max_clock_drift_ms` has passed and whose lineage
    /// is not the top's — in sorted key order, so a replay writes the same sequence. Never the top
    /// record, the slot's sentinel, a permanent marker (review finding 1) or the top lineage's marker.
    /// Steady state per slot: the sentinel, the top record, the top's marker.
    pub(crate) async fn collect_records(&self) -> usize {
        let wall = mycelium_core::sim_seam::wall_now_ms();
        let drift = self.task_ctx.config.max_clock_drift_ms;
        let mut slots = crate::consensus_life::slots_with_records(&self.task_ctx.kv_state);
        if slots.len() > ACCEPTOR_COLLECT_BUDGET {
            let start = mycelium_core::sim_seam::rng_u64_below("consensus/collect-records", slots.len() as u64) as usize;
            slots.rotate_left(start);
            slots.truncate(ACCEPTOR_COLLECT_BUDGET);
        }
        let mut touched = 0;
        for slot in slots {
            let Some(c) = crate::consensus_life::collectable(&self.task_ctx.kv_state, &slot, wall, drift) else { continue };
            if c.dead_keys.is_empty() { continue; }
            // #1133 step 1 (E6): the top against every lower record **before** any is tombstoned — the one look a local
            // write or a WAL replay gets. Counted only: what is collected is unchanged.
            self.task_ctx.split_decisions.judge_slot(&self.task_ctx, &slot, wall);
            // The top, its marker and the sentinel on stable storage **before** anything below them is
            // tombstoned (the review of `ee3d9e4b`, finding 5): a crash between would otherwise leave
            // this node holding neither — `Unknown` until anti-entropy repaired it.
            if !self.sync_top_record(&slot).await { continue; }
            for key in c.dead_keys {
                let upd = self.kv_delete(&key);
                self.wal_try(&upd);
                self.task_ctx.split_decisions.forget_record(&key);
                touched += 1;
            }
        }
        touched
    }

    /// Tombstones `key` in the KV store and gossips the deletion.
    /// Returns the applied tombstone so the caller can hand it to the WAL.
    fn kv_delete(&self, key: &str) -> GossipUpdate {
        let tc  = &self.task_ctx;
        let upd = make_gossip_update(&tc.node_id, tc.default_ttl, Arc::from(key), Bytes::new(), true, &tc.hlc);
        apply_and_notify(&tc.kv_state, &upd);
        mycelium_core::ops::count_local_write(true);
        let tls = tc.tls.get().map(std::sync::Arc::as_ref);
        let msg = make_kv_wire_msg(upd.clone(), tc.node_id.id_hash(), tls);
        dispatch_gossip_try_send(
            &tc.gossip_txs, msg,
            tc.node_id.id_hash(), ForwardHint::All, &tc.kv_state.dropped_frames,
        );
        upd
    }

    /// Like `kv_set` but awaits channel capacity (used by the proposer).
    /// Returns the applied update so the caller can WAL-append the exact entry.
    async fn set_async(&self, key: &str, value: Bytes) -> GossipUpdate {
        let tc  = &self.task_ctx;
        let upd = make_gossip_update(&tc.node_id, tc.default_ttl, Arc::from(key), value, false, &tc.hlc);
        apply_and_notify(&tc.kv_state, &upd);
        mycelium_core::ops::count_local_write(false);
        let tls = tc.tls.get().map(std::sync::Arc::as_ref);
        let msg = make_kv_wire_msg(upd.clone(), tc.node_id.id_hash(), tls);
        dispatch_gossip_send(
            &tc.gossip_txs, msg,
            tc.node_id.id_hash(), ForwardHint::All, &tc.kv_state.dropped_frames,
        ).await;
        upd
    }

    // ── Signal-mesh bridge helpers ───────────────────────────────────────────

    /// True if any `sys/load/{node_id}/*` pheromone entry is `is_opaque`.
    ///
    /// Delegates to the opacity helper in `agent::opacity` so this type
    /// does not scan `KvState` directly.
    fn is_overloaded(&self) -> bool {
        crate::agent::opacity::is_self_opaque(&self.task_ctx.kv_state, &self.task_ctx.node_id)
    }

    /// To `proposer`, for the process of it that asked: the promise or the vote is no answer to its next one.
    fn answer(&self, kind: &str, proposer: NodeId, process: u64, payload: Bytes) {
        mycelium_core::ops::emit_answer(&self.task_ctx, Arc::from(kind), proposer, process, payload);
    }

    fn emit(&self, kind: Arc<str>, scope: SignalScope, payload: Bytes) {
        emit_signal(&self.task_ctx, kind, scope, payload);
    }

    /// Evaluates the Hard topology gate against the current voter set, honouring
    /// any `sys/topology-override/{group}` operator override. Returns:
    /// - `passes`: whether the proposer may commit on this voter set
    /// - `distinct_domains`: count at `spread_depth` (0 when no Hard policy)
    /// - `policy_meta`: `Some((spread_depth, spread_min_distinct))` only when a
    ///   Hard policy is actually being enforced — used to populate
    ///   `ConsensusResult::TopologyUnsatisfied`.
    ///
    /// **`sys/topology-override/{group}` value format**: the override is active
    /// when the KV value is exactly the ASCII bytes `b"true"`. Any other value
    /// (including absent) leaves Hard enforcement in effect. Operators writing
    /// `b"false"` or empty bytes will *not* disable enforcement — this guards
    /// against fat-finger overrides where the presence of the key alone would
    /// otherwise be load-bearing.
    fn topology_check(
        &self,
        voters:     &AHashMap<NodeId, Option<LocalityPath>>,
        group_name: Option<&str>,
    ) -> (bool, usize, Option<(usize, usize)>) {
        let Some(policy) = self.topology_policy.as_ref() else { return (true, 0, None); };
        if policy.enforcement != TopologyEnforcement::Hard { return (true, 0, None); }
        if let Some(name) = group_name {
            let override_key = format!("sys/topology-override/{}", name);
            if let Some(value) = self.get(&override_key)
                && value.as_ref() == b"true" {
                    // Operator override — degrade to no-gate behaviour.
                    return (true, 0, None);
                }
        }
        let (passes, distinct) = evaluate_topology_gate(voters, policy);
        let meta = (policy.spread_depth.unwrap_or(0), policy.spread_min_distinct);
        (passes, distinct, Some(meta))
    }

    async fn emit_async(&self, kind: Arc<str>, scope: SignalScope, payload: Bytes) -> bool {
        emit_signal_async(&self.task_ctx, kind, scope, payload).await
    }

    // ── Payload signing / verification ───────────────────────────────────────

    /// Wraps `bytes` in a `SignedConsensusMsg` when TLS is active; returns
    /// `bytes` unchanged when TLS is disabled (zero overhead on the non-TLS path).
    /// The signature is of the domain `consensus/message`, in this node's fleet.
    pub(crate) fn sign_payload(&self, bytes: Bytes) -> Bytes {
        #[cfg(feature = "tls")]
        if let Some(tls) = self.task_ctx.tls.get() {
            use mycelium_core::sig;
            let key = sig::SecretKey::ed25519(&tls.signing_key());
            if let Ok(signature) = sig::sign(&sig::domain::CONSENSUS_MESSAGE, tls.fleet(), &key, &bytes) {
                let signed = SignedConsensusMsg { msg_bytes: bytes.clone(), signer: self.task_ctx.node_id.clone(), signature };
                if let Ok(encoded) = mycelium_core::serde_fixint::to_vec(&signed) {
                    return Bytes::from(encoded);
                }
            }
        }
        bytes
    }

    /// Decodes `payload` as a `ConsensusMsg`, verifying its Ed25519 signature
    /// first when TLS is enabled. Returns `None` on bad signature or decode failure.
    /// Only a signature of the domain `consensus/message`, made in **this node's** fleet, verifies.
    fn decode_verify(&self, sig: &Signal) -> Option<ConsensusMsg> {
        // Test-only (#874 PR 1): count each decode, which under `[tls]` is one signature verification.
        #[cfg(test)]
        if let Some(t) = crate::agent::tasks::send_tally::for_node(&self.task_ctx.node_id)
            && let Some(l) = (t.classify_decode)(&self.task_ctx.node_id, sig) {
            t.count(&l);
        }
        let msg = self.decode_verify_uncounted(&sig.payload);
        if msg.is_none() {
            // Once per received message, not per decode: every proposal in flight here decodes the same vote.
            self.task_ctx.consensus_refused.note_unverified(sig.nonce);
        }
        msg
    }

    /// [`decode_verify`](Self::decode_verify) without the count.
    pub(crate) fn decode_verify_uncounted(&self, payload: &Bytes) -> Option<ConsensusMsg> {
        #[cfg(feature = "tls")]
        if let Some(tls) = self.task_ctx.tls.get() {
            let signed: SignedConsensusMsg =
                mycelium_core::serde_fixint::from_slice(payload).ok()?;
            // The keys this node trusts for the signer (post-360 plan row Q): its anchored, unrevoked keys — the one
            // answer every verifier reads, and a set, so a rotated key still validates an in-flight message. An unknown
            // signer has none and is refused.
            let keys = self.task_ctx.trusted_public_keys(&signed.signer);
            let domain = &mycelium_core::sig::domain::CONSENSUS_MESSAGE;
            if let Err(refusal) = mycelium_core::sig::verify(domain, tls.fleet(), &keys, &signed.msg_bytes, &signed.signature) {
                tracing::warn!("dropping consensus msg from {}: {refusal}", signed.signer);
                return None;
            }
            let msg = decode_consensus_msg(&signed.msg_bytes)?;
            // Bind the message's CLAIMED authority to the VERIFIED signer. The signature proves only
            // that `signed.signer` produced the bytes — not that the `voter`/`proposer` named INSIDE
            // is that same node. Without this, one node holding one valid identity key could sign N
            // votes each naming a different `voter` and forge a quorum with zero peers agreeing
            // (audit 2026-07-15 pass 2). This closes the vote/propose impersonation vector.
            if !signer_authorized(&msg, &signed.signer) {
                tracing::warn!(
                    signer = %signed.signer,
                    "dropping consensus msg: signer does not match the vote/propose identity it claims",
                );
                return None;
            }
            return Some(msg);
        }
        decode_consensus_msg(payload)
    }

    // ── Proposer ─────────────────────────────────────────────────────────────

    /// Runs one full proposal attempt sequence for `slot`.
    ///
    /// Called by `ConsensusHandle::group_propose` and `ConsensusHandle::cluster_propose`.
    ///
    /// `opaque_recompute` — when `Some`, `propose` registers for `BOUNDARY_OPAQUE` signals
    /// and re-evaluates the effective quorum size mid-ballot when any member transitions.
    /// The callback is built by the call site so `propose` does not read `KvState`
    /// directly — the opacity query strategy is an injected dependency.
    /// [`propose_inner`](Self::propose_inner), with one translation: a commit of a value **other
    /// than the caller's** — adopted in phase 1 from what a quorum had already accepted — is
    /// reported as [`Superseded`](ConsensusResult::Superseded). The slot was decided, and not for
    /// what the caller asked; a caller acting on `Committed` would otherwise act on its own value
    /// while the slot holds another (second review, M3).
    ///
    /// Answers with the commit's receipt, for a caller that reports this node's durability; [`propose`](Self::propose)
    /// is the same proposal for one that does not.
    #[allow(clippy::too_many_arguments)]
    pub(crate) async fn propose_receipt(
        &self,
        scope:             SignalScope,
        slot:              Arc<str>,
        value:             Bytes,
        quorum_size:       usize,
        config:            ConsensusConfig,
        opaque_recompute:  Option<OpaqueRecompute>,
    ) -> Proposed {
        let asked = value.clone();
        let (mut end, last_wait) = (Ending::of(&config), config.phase1_timeout);
        let proposed = own_or_superseded(
            self.propose_inner(scope, slot, value, quorum_size, config, opaque_recompute, None, &mut end).await,
            &asked,
        );
        self.settle(proposed, &end, last_wait).await
    }

    /// [`propose_receipt`](Self::propose_receipt), answering with the outcome alone.
    #[allow(clippy::too_many_arguments)]
    pub(crate) async fn propose(
        &self,
        scope:             SignalScope,
        slot:              Arc<str>,
        value:             Bytes,
        quorum_size:       usize,
        config:            ConsensusConfig,
        opaque_recompute:  Option<OpaqueRecompute>,
    ) -> ConsensusResult {
        outcome(self.propose_receipt(scope, slot, value, quorum_size, config, opaque_recompute).await)
    }

    /// **A carry ballot** (migration step 3, `agent::migration`): proposes `envelope` — a predecessor's acceptance,
    /// a decision envelope for `slot` — into electorate `group`, with the successor's own phase 1 deciding whether an
    /// acceptance it already holds outranks it. Unlike [`propose`](Self::propose) it does **not** stop at a live
    /// decision record for the slot: a value decided in the predecessor whose record reached this node is still
    /// carried, so that a successor majority holds it (a record is gossip, held by whoever received it; an
    /// acceptance is what a quorum answers with). `Committed` with the envelope decided, or `Superseded` when the
    /// successor had already chosen another value above it; the door admits it before the completion.
    pub(crate) async fn propose_carry(
        &self, group: &str, predecessor: &str, slot: &Arc<str>, envelope: Bytes, quorum: usize, above: u64,
    ) -> ConsensusResult {
        let asked = envelope.clone();
        let mut end = Ending::new(Duration::MAX);
        let proposed = self.propose_inner(
            SignalScope::Group(Arc::from(group)), Arc::clone(slot), envelope, quorum,
            crate::agent::electorate::decision_config(), None, Some((predecessor, above)), &mut end,
        ).await;
        // Not settled against the slot: a live record there may be the predecessor's, which a carry does not stop at.
        if proposed.is_err() { end.count_timeout(); }
        outcome(own_or_superseded(proposed, &asked))
    }

    #[allow(clippy::too_many_arguments)]
    async fn propose_inner(
        &self,
        scope:             SignalScope,
        slot:              Arc<str>,
        value:             Bytes,
        quorum_size:       usize,
        config:            ConsensusConfig,
        opaque_recompute:  Option<OpaqueRecompute>,
        carry_ballot:      Option<(&str, u64)>,
        end:               &mut Ending,
    ) -> Proposed {
        // A carry ballot starts above every ballot the manifests reported promised or accepted in the predecessor
        // (review 5): the gossiped ballot and decided keys may lag what a retired member holds.
        let (carry_ballot, carry_above) = match carry_ballot { Some((p, above)) => (Some(p), above), None => (None, 0) };
        let ballot_key = format!("{}{}", consensus_ns::BALLOT, &*slot);
        let commit_key = format!("{}{}", consensus_ns::COMMITTED, &*slot);

        // **A proposer counts itself, so it must be in the roster it counts itself toward.** The
        // promise and the vote below are inserted for this node unconditionally; the quorum came
        // from the group's roster. Checked here, at the one door both the library and the gateway
        // reach (`ConsensusHandle::group_propose`, `http::overlay_group_propose`), so no caller can
        // reach the counting for a group this node has not joined. A cluster proposal has no
        // roster: every node is in it. `cross_propose` never counts itself (its claim is a gate).
        if let SignalScope::Group(group) = &scope {
            let my_key = format!("{}{}", grp_prefix(group), self.task_ctx.node_id);
            if self.get(&my_key).is_none() {
                tracing::warn!(slot = %slot, group = %group, "consensus: refusing to propose to a group this node is not in");
                return Err(ConsensusResult::NotAMember { slot, group: Arc::clone(group) });
            }
        }

        // The value this proposer is currently carrying. It starts as the caller's, and is
        // **replaced** by any higher-balloted accepted value an acceptor reports — accepted-value
        // preservation, without which a retry at `ballot + 1` can overwrite what a quorum already
        // accepted. `adopted_from` is the ballot the current value was accepted at (0 = ours).
        let mut adopted_from: u64 = 0;

        let mut quorum_size = quorum_size;
        // **P2: an exclusive outcome is decided by an electorate group, pinned by identity** (decision record
        // §8), checked here for the same reason as the membership above: the library and the gateway both reach
        // this door. It reads the caller's value, before it is wrapped in the decision envelope.
        let mut opaque_recompute = opaque_recompute;
        let tag = match self.electorate_door(&scope, &slot, &value, &config, carry_ballot) {
            Ok(tag) => tag,
            Err(refused) => return Err(refused.into_result(slot)),
        };
        // A carry ballot is only ever a proposal on an electorate group (the door refuses it elsewhere).
        if carry_ballot.is_some() && tag.is_none() {
            return Err(DoorRefusal::mismatch(None, "a carry ballot needs an electorate group").into_result(slot));
        }
        if let Some(t) = &tag {
            // The quorum is a strict majority of the members (a genesis: all of them), whatever the caller
            // computed — and opacity does not shrink it (#601's review, finding 3).
            quorum_size = quorum_size.max(t.quorum);
            opaque_recompute = None;
        }
        // This node's own promise and vote count toward the quorum below; on a slot whose forgotten promise was
        // detected they are withheld like any other answer (`acceptor_guard`).
        if crate::agent::acceptor_guard::withheld(&self.task_ctx, &slot) {
            return Err(crate::agent::acceptor_guard::withheld_timeout(&self.task_ctx, slot, 0, quorum_size));
        }
        // Register for BOUNDARY_TRANSPARENT signals so we can re-evaluate quorum
        // mid-ballot when previously-opaque members become available.
        // Watch for BOUNDARY_OPAQUE: a member going opaque shrinks active_members,
        // which may lower the quorum threshold below votes already collected.
        let mut opaque_rx = if opaque_recompute.is_some() {
            Some(self.task_ctx.signal_handlers.register_with_capacity(
                Arc::from(signal_kind::BOUNDARY_OPAQUE), 8,
            ))
        } else {
            None
        };

        // Build trust set once before the ballot loop — it doesn't change mid-round.
        let trust_set: Option<AHashSet<u64>> = if self.use_trust_slices {
            if let SignalScope::Group(ref group_name) = scope {
                let key = format!("{}{}/{}", consensus_ns::TRUST, group_name, self.task_ctx.node_id);
                self.get(&key).and_then(|b| {
                    mycelium_core::serde_fixint::from_slice::<Vec<NodeId>>(&b).ok()
                }).map(|peers| peers.iter().map(|p| p.id_hash()).collect())
            } else {
                None
            }
        } else {
            None
        };
        // An electorate group's roster is the vote filter; a declared trust slice narrows it further.
        let trust_set = electorate_vote_filter(trust_set, tag.as_ref().map(|t| t.voters.clone()));

        // Above the slot's decided ballot too: the ballot key is no longer reset at commit, but it is
        // gossiped and may lag what this node knows was decided.
        let Some(mut ballot) = next_ballot(self.read_ballot(&ballot_key).max(self.floor(&slot)).max(carry_above)) else {
            return Err(self.ballots_exhausted(slot, 0, quorum_size));
        };
        let mut votes_last_ballot: usize = 0;
        // How the latest attempt ended — what a timeout is labelled by (doc-coverage run 22, gap 3).
        let mut last = LastAttempt::None;
        // Captured topology-gate failure from the most recent ballot that
        // reached quorum-by-count but failed the Hard gate. Used to surface
        // `TopologyUnsatisfied` after all ballots are exhausted.
        let mut topology_failed: Option<(usize, usize, usize)> = None;

        // Epoch lease window (ms) for this proposal, if configured.
        let lease_ms = config.committed_lease_secs.map(|s| s.saturating_mul(1000));
        // A slot already committed with the *same* value under a lease may be
        // re-proposed while live — a successful re-commit refreshes the commit
        // timestamp (lease renewal). Any other live commitment supersedes us.
        // Takes the current value explicitly: the proposer may **adopt** a reported accepted value
        // between ballots, so a closure capturing `value` would pin it and go stale.
        // A carry ballot never stops at a live record: the record may be the predecessor's, held here by gossip and
        // by no successor majority — which is what the carry brings over (migration step 3).
        let superseded_by_live = |existing: &[u8; 32], current: &Bytes| -> bool {
            carry_ballot.is_none() && !(lease_ms.is_some() && raw_of(current).map(|r| value_digest(&r)).as_ref() == Some(existing))
        };
        // Row A: the value Paxos decides is the decision envelope — the caller's value with its
        // window, lineage, proposer and token (design §2.1). Built once, at the first ballot. A carry
        // ballot's value already is an envelope — the predecessor's acceptance, carried whole — and
        // is proposed as it is.
        let carry = if carry_ballot.is_some() {
            let Some(own) = crate::consensus_life::Envelope::decode(&value).filter(|e| e.slot == *slot) else {
                return Err(DoorRefusal::mismatch(None, "a carry ballot proposes a decision envelope for its slot").into_result(slot));
            };
            Carry { own, renewing: None, legacy_term: crate::consensus_life::Term::Permanent }
        } else {
            self.build_carry(&slot, &value, lease_ms, ballot)
        };
        let mut value = if carry_ballot.is_some() { value } else { carry.own.encode() };
        end.proposes(self, &slot, &carry.own, lease_ms.is_some(), quorum_size);
        let own_bytes = value.clone();
        // A carry that asks where each acceptance was made (CR30) starts every ballot from the envelope it carries,
        // and adopts only what that ballot's phase 1 hears: a value a refusal reported, or one an earlier ballot's
        // phase 1 adopted and this node never accepted, is no acceptance of the successor's. (What this node did
        // accept at an earlier ballot is in its own memory, made in the successor, and phase 1 hears it.)
        let carried = (carry_ballot.is_some() && self.asks_tagged()).then(|| value.clone());

        // Extract the group name once for `sys/topology-override/{group}` lookups
        // and for completing the TopologyUnsatisfied return.
        let group_name: Option<Arc<str>> = match &scope {
            SignalScope::Group(g) => Some(Arc::clone(g)),
            _                     => None,
        };

        let mut rivals = Rivals::listen(&self.task_ctx);
        for _attempt in 0..config.max_ballots {
            end.ballots = _attempt + 1;
            // Re-checked per ballot: a slot withheld while this proposal ran ends it here, before its own promise.
            if crate::agent::acceptor_guard::withheld(&self.task_ctx, &slot) {
                return Err(crate::agent::acceptor_guard::withheld_timeout(&self.task_ctx, slot, _attempt, quorum_size));
            }
            if let Some(existing) = self.live_digest(&slot)
                && superseded_by_live(&existing, &value) {
                    let ballot = self.read_ballot(&ballot_key);
                    return Err(live_decision_refusal(slot, &existing, &carry.own.value_digest, ballot));
                }

            // Early exit when all members are opaque — waiting for votes is futile.
            if let Some(ref or) = opaque_recompute {
                let opaque = (or.count_opaque)();
                if opaque >= or.total_members {
                    #[cfg(feature = "metrics")]
                    metrics::counter!("mycelium_consensus_timeouts_total", "reason" => "all_opaque")
                        .increment(1);
                    return Err(ConsensusResult::Timeout {
                        slot,
                        ballots_tried: 0,
                        votes_last_ballot: 0,
                        quorum_required: quorum_size,
                    });
                }
            }

            // Register before emitting so no reply can arrive before we listen — one pair for both
            // phases, so a vote racing ahead of the last promise is not lost between them.
            let mut vote_rx = self.task_ctx.signal_handlers.register_with_capacity(
                Arc::from(consensus_kind::VOTE), 512,
            );
            let mut nack_rx = self.task_ctx.signal_handlers.register_with_capacity(
                Arc::from(consensus_kind::NACK), 64,
            );

            // **Phase 1: ask a quorum what it has accepted before proposing anything** — see
            // `ConsensusMsg::PrepareTerm`. Whatever the promise quorum reports at its highest ballot
            // is what this ballot must carry.
            if let Some(envelope) = &carried {
                value = envelope.clone();
                adopted_from = 0;
            }
            let needed = quorum_size;
            let bound_ms = if carry_ballot.is_some() { None } else { self.asks_clocks(&slot, value == own_bytes, end, tag.as_ref()) };
            let phase1 = self.prepare_phase(
                &mut vote_rx, &mut nack_rx, &scope, &slot, ballot, &value,
                &|p: &AHashSet<NodeId>| p.len() >= needed,
                trust_set.as_ref(), tag.as_ref(), config.phase1_timeout, &carry, bound_ms,
            ).await;
            let retry_floor = match phase1 {
                Phase1::Ready(Phase1Choice::Keep) => {
                    if let Some(Err(detail)) = bound_ms.map(|ms| self.clock_still_fits(&carry.own, &end.began, ms)) {
                        return Err(clock_apart(slot, detail));
                    }
                    None
                }
                Phase1::ClockApart(detail) => return Err(clock_apart(slot, detail)),
                Phase1::Ready(Phase1Choice::Adopt(ab, v)) => {
                    adopted_from = ab;
                    value = v;
                    None
                }
                Phase1::DecidedOtherwise(told) => {
                    note_told(&self.task_ctx, &carry.own, told);
                    return Err(ConsensusResult::Superseded {
                        slot,
                        ballot: self.read_ballot(&ballot_key),
                    });
                }
                Phase1::Ready(Phase1Choice::Blocked) => {
                    last = LastAttempt::Blocked;
                    Some(0)
                }
                Phase1::Short(others) => {
                    last = LastAttempt::Prepare { others };
                    Some(0)
                }
                Phase1::Refused(seen) => {
                    last = LastAttempt::Contended;
                    Some(seen)
                }
                Phase1::Unrecorded => return Err(self.unrecorded(slot, _attempt + 1, quorum_size)),
                Phase1::Stale(seen) => return Err(stale_result(slot, &scope, tag.as_ref(), seen)),
                Phase1::Closed => return Err(gate_refused(slot, tag.as_ref())),
            };
            if let Some(floor) = retry_floor {
                if last == LastAttempt::Contended && _attempt + 1 < config.max_ballots { self.stand_back(&slot, (ballot, floor), &mut rivals, end).await; }
                if _attempt + 1 < config.max_ballots { ballot_retry_pause(config.ballot_retry_jitter_ms).await; }
                let Some(next) = next_ballot(floor.max(self.read_ballot(&ballot_key)).max(ballot)) else {
                    return Err(self.ballots_exhausted(slot, _attempt + 1, quorum_size));
                };
                ballot = next;
                continue;
            }
            last = LastAttempt::Vote;

            // Phase 2 listens on a fresh refusal channel: a refusal of this ballot's *prepare*, still
            // queued after the promise quorum formed, would otherwise abort a ballot already won.
            nack_rx = self.task_ctx.signal_handlers.register_with_capacity(
                Arc::from(consensus_kind::NACK), 64,
            );

            // **Claim this node's vote before proposing, not after.** Proposing a value *is*
            // accepting it, so it goes through this node's shared acceptor memory — the same gate
            // every other vote passes. Order matters as much as the check: claiming after the
            // broadcast would let this node propose a value it then discovers it may not vote for,
            // and the acceptors that had already accepted it would be holding that ballot against
            // the value this node actually owes its vote to.
            if let Some(existing) = self.live_digest(&slot)
                && superseded_by_live(&existing, &value) {
                    let ballot = self.read_ballot(&ballot_key);
                    return Err(live_decision_refusal(slot, &existing, &carry.own.value_digest, ballot));
                }
            let floor = self.floor(&slot);
            // And before this node's own vote: withheld since the prepare phase began means no vote (finding 5).
            if crate::agent::acceptor_guard::withheld(&self.task_ctx, &slot) {
                return Err(crate::agent::acceptor_guard::withheld_timeout(&self.task_ctx, slot, _attempt + 1, quorum_size));
            }
            // Through the electorate's gate, inside the same `compute` as the claim (P2 round 2, finding 1): a
            // superseding genesis adopted here since the door ends this proposal, by name.
            let gate = tag.as_ref().map(|t| &t.gate);
            let made_in = self.made_in(gate);
            #[cfg(test)]
            let refused_by_hook = test_refuse_own_claim(&self.task_ctx.node_id, &slot);
            #[cfg(not(test))]
            let refused_by_hook = false;
            let claimed = if refused_by_hook { Some(false) } else {
                self.claim_gated(gate, || {
                    claim_envelope_in(&self.task_ctx.consensus_accepted, &slot, ballot, &value, self.task_ctx.node_id.id_hash(), floor, made_in)
                })
            };
            if claimed.is_none() && tag.is_some() {
                return Err(gate_refused(slot, tag.as_ref()));
            }
            if claimed != Some(true) {
                // Already committed to a different value at this ballot. Cannot win here; move up
                // rather than emit a proposal we are not entitled to support.
                last = LastAttempt::Contended;
                if _attempt + 1 < config.max_ballots { self.stand_back(&slot, (ballot, ballot), &mut rivals, end).await; }
                let Some(next) = next_ballot(ballot.max(self.read_ballot(&ballot_key))) else {
                    return Err(self.ballots_exhausted(slot, _attempt + 1, quorum_size));
                };
                ballot = next;
                continue;
            }
            // Bookkeeping only (#1116): a lock door that registered a watch for this value learns the token of the
            // envelope its own acceptor just accepted. Changes nothing this proposal does.
            note_own_claim(&self.task_ctx, &slot, &value);
            end.claimed |= value == own_bytes;
            // Durable before the proposal leaves, for the same reason the voter records before its
            // vote leaves: a proposal is an acceptance, and an acceptance a restart forgets is one
            // this node can contradict.
            if !self.persist_acceptor(&slot).await {
                return Err(self.unrecorded(slot, _attempt + 1, quorum_size));
            }

            self.raise_ballot(&ballot_key, ballot).await;

            let propose_msg = match &tag {
                Some(t) if t.carry.is_some() => ConsensusMsg::CarryPropose {
                    slot: Arc::clone(&slot), ballot, envelope: value.clone(),
                    proposer: self.task_ctx.node_id.clone(), epoch: t.epoch, electorate: t.digest,
                    predecessor: t.carry.clone().unwrap_or_default(),
                },
                Some(t) => ConsensusMsg::ProposeIn {
                    slot: Arc::clone(&slot), ballot, envelope: value.clone(),
                    proposer: self.task_ctx.node_id.clone(), epoch: t.epoch, electorate: t.digest,
                },
                None => ConsensusMsg::ProposeTerm {
                    slot: Arc::clone(&slot), ballot, envelope: value.clone(),
                    proposer: self.task_ctx.node_id.clone(),
                },
            };
            self.emit_async(
                Arc::from(consensus_kind::PROPOSE), scope.clone(), self.sign_payload(encode_consensus_msg(&propose_msg)),
            ).await;
            // A genesis's, a retirement's or a completion's commit carries its certificate: the signed votes
            // that decided it, this node's own included.
            let mut cert: Option<Vec<Bytes>> = tag.as_ref().filter(|t| t.certified(&slot)).map(|_| {
                let own = ConsensusMsg::VoteForValue {
                    slot: Arc::clone(&slot), ballot, voter: self.task_ctx.node_id.clone(),
                    value_digest: value_digest(&value), locality: None, asked_by: self.task_ctx.names.mine(),
                };
                vec![self.sign_payload(encode_consensus_msg(&own))]
            });

            // Voter dedup map per (slot, ballot). NodeId-keyed so each voter contributes
            // exactly once even if they re-emit; the Option<LocalityPath> value is required
            // for Hard topology gate evaluation. Cannot use signal_handlers.quorum_for_group
            // here: the sender_log records (sender, received_at) without slot/ballot
            // correlation, so it would conflate votes from different rounds.
            //
            // Membership changes mid-ballot are intentionally ignored. The group member
            // set is captured once before the ballot loop (in group_propose) and the quorum
            // threshold is fixed for that ballot's lifetime. A joining member's votes do not
            // count toward this ballot; a leaving member's existing vote remains counted.
            let mut voters: AHashMap<NodeId, Option<LocalityPath>> = AHashMap::new();
            voters.insert(self.task_ctx.node_id.clone(), self.self_locality.clone());

            // Single-node quorum check before entering the collect loop.
            if let Some(res) = self.try_commit_if_ready(
                &voters, quorum_size, group_name.as_deref(),
                &scope, &slot, ballot, &value, &ballot_key, &commit_key, lease_ms, cert.as_deref(),
            ).await {
                return res;
            }

            // Drive one ballot attempt.
            let deadline = time::Instant::now() + config.phase1_timeout;
            let outcome = self.collect_one_ballot(
                &mut voters, &mut quorum_size,
                &mut vote_rx, &mut nack_rx, &mut opaque_rx,
                deadline,
                &slot, ballot, &value, &scope,
                &ballot_key, &commit_key,
                group_name.as_deref(),
                trust_set.as_ref(),
                opaque_recompute.as_ref(),
                lease_ms,
                tag.as_ref(),
                cert.as_mut(),
            ).await;

            let mut nack_ballot = 0u64;
            match outcome {
                BallotOutcome::Committed(res) => return res,
                BallotOutcome::Stale(seen) => return Err(stale_result(slot, &scope, tag.as_ref(), seen)),
                BallotOutcome::NackHigher(b, reported) => {
                    // Refused at this ballot: another proposer is ahead — contention, however few
                    // votes had arrived (the review of #579).
                    last = LastAttempt::Contended;
                    nack_ballot = b;
                    // **Accepted-value preservation.** An acceptor that refused us reported what
                    // it already holds; the next ballot must carry *that* value, not ours. Without
                    // this the retry is `ballot + 1` with the proposer's original value, which can
                    // replace a value a quorum already accepted — acceptors permit it, because any
                    // strictly greater ballot passes `may_cast_vote`.
                    if carried.is_none()
                        && let Some((ab, v, is_env)) = reported
                        && ab >= adopted_from
                        && let (_, _, Some(env)) = carry.report(&slot, ab, None, Some(v), is_env)
                        && !carry.renews(&env) {
                            adopted_from = ab;
                            value = env;
                        }
                }
                BallotOutcome::Timeout => {}
            }

            if let Some(existing) = self.live_digest(&slot)
                && superseded_by_live(&existing, &value) {
                    let ballot = self.read_ballot(&ballot_key);
                    return Err(live_decision_refusal(slot, &existing, &carry.own.value_digest, ballot));
                }

            votes_last_ballot = voters.len();
            // If this ballot reached quorum-by-count but failed the Hard gate,
            // remember it for the final TopologyUnsatisfied return.
            if voters.len() >= quorum_size {
                let (passes, distinct, meta) = self.topology_check(&voters, group_name.as_deref());
                if !passes
                    && let Some((depth, required)) = meta {
                        topology_failed = Some((distinct, required, depth));
                    }
            }

            if nack_ballot > 0 && _attempt + 1 < config.max_ballots { self.stand_back(&slot, (ballot, nack_ballot), &mut rivals, end).await; }
            if _attempt + 1 < config.max_ballots { ballot_retry_pause(config.ballot_retry_jitter_ms).await; }
            let Some(next) = next_ballot(nack_ballot.max(self.read_ballot(&ballot_key)).max(ballot)) else {
                return Err(self.ballots_exhausted(slot, _attempt + 1, quorum_size));
            };
            ballot = next;
        }

        // This proposer's own vote is in `voters`; the label asks whether anyone *else* answered.
        end.spent = Some((last, votes_last_ballot.saturating_sub(1)));
        // After exhausting max_ballots: prefer TopologyUnsatisfied over Timeout
        // when the last attempt reached quorum but failed the gate — the caller
        // needs to distinguish "not enough voters" from "voters not diverse enough."
        if let Some((distinct, required, depth)) = topology_failed {
            return Err(ConsensusResult::TopologyUnsatisfied {
                slot,
                ballot,
                voters_seen:      votes_last_ballot,
                quorum_required:  quorum_size,
                distinct_domains: distinct,
                domains_required: required,
                spread_depth:     depth,
            });
        }

        Err(ConsensusResult::Timeout {
            slot,
            ballots_tried: config.max_ballots,
            votes_last_ballot,
            quorum_required: quorum_size,
        })
    }

    /// **Stand back for the proposer this one lost a ballot to** (#882): wait before drawing the next ballot, because
    /// drawing it at once pre-empts a rival that is about to win, which then does the same back, until nobody has a ballot
    /// left. It lasts while [`rival_ahead`](Self::rival_ahead) and no decision is seen here, at most [`STAND_BACK_MAX`],
    /// and no longer than the caller has left. `lost` is the ballot that was refused, and the one the refusal named.
    ///
    /// **It moves only the moment a proposer draws its next ballot.** No promise, no acceptance and no vote depends on it,
    /// so what can be decided is what could be without it. Proposers that hear each other are in one order, by ballot and
    /// then by node, so one of them is ahead of all and does not wait; and one whose rival died goes on when the bound ends.
    async fn stand_back(&self, slot: &str, lost: (u64, u64), rivals: &mut Rivals, end: &Ending) {
        let since = mycelium_core::sim_seam::mono_instant();
        while self.live_digest(slot).is_none() && self.rival_ahead(slot, lost, rivals) {
            let left = STAND_BACK_MAX.saturating_sub(mycelium_core::sim_seam::mono_elapsed(&since)).min(end.left());
            if left.is_zero() { return; }
            mycelium_core::sim_seam::sleep_ms("consensus/stand-back", STAND_BACK_POLL_MS.min(left.as_millis().max(1) as u64)).await;
        }
    }

    /// Whether another proposer is ahead of this node's ballot `lost.0` for `slot`, which a refusal naming `lost.1` ended:
    ///
    /// - this node's own acceptor is promised to it, and the promise is still good: one at or below the slot's floor is
    ///   over, its ballot decided and that decision ended;
    /// - or that acceptor has not heard the ballot that refused this one, whose prepare is then on its way;
    /// - or its prepare was heard here at a higher ballot, or at the same one from a node that sorts higher. Proposers that
    ///   start together draw the same ballot; each one's own acceptor is then promised to itself and refuses the others, and
    ///   without this none would let another by.
    fn rival_ahead(&self, slot: &str, lost: (u64, u64), rivals: &mut Rivals) -> bool {
        let me = self.task_ctx.node_id.id_hash();
        rivals.hear(self, slot);
        if rivals.highest > (lost.0, me) { return true; }
        let Some((promised, to)) = self.task_ctx.consensus_accepted.pin().get(slot).map(|a| (a.promised, a.promised_to)) else { return true };
        promised < lost.1 || (promised > self.floor(slot) && to.is_some_and(|to| to != me && to != FLOOR_SENTINEL))
    }

    /// **What the slot says once a proposal has not committed** (#877, #882). Every proposal of a caller's value ends here;
    /// a carry ballot does not.
    ///
    /// A proposal that spent its ballots used to answer `Timeout` without looking, though a rival may have decided the
    /// slot meanwhile, for the caller's own value too: a rival's phase 1 adopts what this node accepted. So the slot is
    /// read now, and when the last ballot was refused, for up to `wait` more and no longer than the caller has
    /// (`ConsensusConfig::rival_wait`), until it shows a live decision:
    ///
    /// - **this proposal's own envelope**, accepted by this node's own acceptor during this proposal: committed, unless the
    ///   caller takes only votes counted here (`ConsensusConfig::counted_here`);
    /// - the caller's value in another envelope, or in one this node did not accept: `AlreadyDecided`;
    /// - another value: `Superseded`.
    ///
    /// **The decision that stood when the proposal began is none of these**: a renewal that was not decided finds its own
    /// earlier term there, and that term says nothing about the renewal. It is a `Timeout`.
    ///
    /// Nothing live, and the proposal's own answer stands. An own decision that is over, or that the slot's top record
    /// has replaced, is not live and is never reported as committed. A refusal inside the loop is read again too: it may
    /// have named the decision by the value the proposal carried rather than by the caller's.
    ///
    /// The read is of gossiped records, as every reading of a decision is; `claimed` is what this node knows itself.
    async fn settle(&self, proposed: Proposed, end: &Ending, wait: Duration) -> Proposed {
        let mut refused = match proposed { Ok(receipt) => return Ok(receipt), Err(refused) => refused };
        let named = matches!(refused, ConsensusResult::Superseded { .. } | ConsensusResult::AlreadyDecided { .. });
        if let Some(own) = &end.own && (named || end.spent.is_some()) {
            let wait = if matches!(end.spent, Some((LastAttempt::Contended, _))) { wait } else { Duration::ZERO };
            let since = mycelium_core::sim_seam::mono_instant();
            let wait = wait.min(end.left());
            loop {
                if let Some(found) = self.decided_meanwhile(own, end).await { return found; }
                let left = wait.saturating_sub(mycelium_core::sim_seam::mono_elapsed(&since));
                if left.is_zero() { break; }
                mycelium_core::sim_seam::sleep_ms("consensus/decision-wait", DECISION_POLL_MS.min(left.as_millis().max(1) as u64)).await;
            }
        }
        // A renewal that had come to carry a rival's value stopped at its own earlier term.
        let stopped_at_own_term = end.renews && matches!(refused, ConsensusResult::AlreadyDecided { .. });
        if stopped_at_own_term && let Some(own) = &end.own {
            refused = ConsensusResult::Timeout {
                slot: Arc::from(own.slot.as_str()), ballots_tried: end.ballots, votes_last_ballot: 0, quorum_required: end.quorum,
            };
        }
        if matches!(refused, ConsensusResult::Timeout { .. }) {
            end.count_timeout();
            if let Some(own) = &end.own && (stopped_at_own_term || matches!(end.spent, Some((LastAttempt::Contended, _)))) {
                note_contended(&self.task_ctx, own);
            }
        }
        Err(refused)
    }

    /// The slot's live decision as [`settle`](Self::settle) reads it for the proposal of `own`; `None` when none is live, or
    /// only the one that stood when the proposal began.
    async fn decided_meanwhile(&self, own: &crate::consensus_life::Envelope, end: &Ending) -> Option<Proposed> {
        use crate::consensus_life::SlotView;
        let slot: Arc<str> = Arc::from(own.slot.as_str());
        let (ballot, digest, mine) = match crate::consensus_life::read_slot(&self.task_ctx.kv_state, &slot, mycelium_core::sim_seam::wall_now_ms()) {
            SlotView::Top(top) if !top.ended => {
                if end.stood.as_ref().is_some_and(|stood| top.env.is_the_same_decision(stood)) { return None; }
                (top.ballot, top.env.value_digest, end.claimed && !end.counted_here && top.env.is_the_same_decision(own))
            }
            SlotView::Top(_) | SlotView::Unknown | SlotView::NoRecord => return None,
        };
        if !mine {
            return Some(Err(live_decision_refusal(slot, &digest, &own.value_digest, ballot)));
        }
        let value = own.value.clone()?;
        let durability = self.sync_decision(own, ballot).await;
        Some(Ok(crate::CommitReceipt::new(slot, value, ballot, durability)))
    }

    /// Put the records a reader needs for `own`, decided at `ballot` by another proposer, on this node's stable storage,
    /// and say what that came to, as `commit_decision` does for a commit of this node's own: one bound for a log that does
    /// not answer, and the records after it handed over without a wait.
    async fn sync_decision(&self, own: &crate::consensus_life::Envelope, ballot: u64) -> crate::LocalDurability {
        // Before the first write, as there.
        let wal_open = self.task_ctx.wal.get().is_some();
        let mut keys = vec![crate::consensus_life::sentinel_key(&own.slot)];
        if own.stored().1.is_some() { keys.push(crate::consensus_life::value_key(&own.slot, &own.value_digest)); }
        keys.push(crate::consensus_life::record_key(&own.slot, ballot));
        let mut persisted = Synced::Yes;
        for key in keys {
            let held = self.task_ctx.kv_state.store.pin().get(key.as_str()).and_then(|e| e.data.clone().map(|v| (v, e.timestamp)));
            persisted = match held {
                Some((value, stamp)) => {
                    let upd = mycelium_core::framing::make_gossip_update_stamped(
                        &self.task_ctx.node_id, self.task_ctx.default_ttl, Arc::from(key.as_str()), value, false, stamp);
                    self.persist_next(persisted, &own.slot, &upd, "a decision another proposer committed").await
                }
                // Replaced or gone since it was read: there is nothing to put on the disk.
                None => Synced::Failed,
            };
        }
        if ballot > self.decided_floor(&own.slot) {
            let upd = self.decided_update(&own.slot, ballot);
            persisted = self.persist_next(persisted, &own.slot, &upd, "decided ballot").await;
        }
        self.local_durability(wal_open, persisted)
    }

    /// What a receipt says of this node's disk, given what is known of a commit's records and whether the WAL was open when
    /// the first of them was written.
    fn local_durability(&self, wal_open: bool, persisted: Synced) -> crate::LocalDurability {
        use crate::LocalDurability;
        match (self.task_ctx.config.persistence.is_some(), wal_open, persisted) {
            (false, ..) => LocalDurability::NotConfigured,
            // The commit path forces `append_sync`, which fsyncs in every `SyncMode`, so this is genuinely on disk —
            // unlike the ordinary write path, where `Async`/`Os` leaves the record `Buffered`.
            (true, true, Synced::Yes) => LocalDurability::OnDisk,
            (true, true, Synced::Unknown { handed }) => LocalDurability::Unknown(format!(
                "the log did not answer for the commit's records within {} ms; {}",
                self.task_ctx.config.wal_ack_timeout_ms,
                if handed { "it holds them and may still write them" }
                else { "its queue had no room for at least one, which was not handed to it and which only a snapshot of the store will write" },
            )),
            (true, true, Synced::Failed) => LocalDurability::Failed(
                "the commit's WAL append did not acknowledge; durability not established".into(),
            ),
            (true, false, _) => LocalDurability::Failed(
                "persistence is configured but this node's WAL is not open; nothing was written".into(),
            ),
        }
    }

    /// **The scope this node's phase-2 vote goes at** — the one place it is chosen, for every proposal its listener
    /// votes on (#874; design note §9, deprecations §229 and §262). Phase-1 promises, refusals and carry manifest
    /// pages always go `Individual` and do not come here.
    ///
    /// `Individual(proposer)` only where that is measured cheaper (the maintainer's decision of
    /// 2026-12-16; §6.4's precondition, "no electorate pays more than today"):
    /// - a `Cluster` proposal (§8.10's Cluster cell: 4 794 sends against 17 148), and a `Groups` one, which forwards as
    ///   `ForwardHint::All` like a `Cluster` frame (`mycelium_core::ops`), so the same comparison applies (*inferred*);
    /// - a `Group(g)` proposal when this node holds a verified electorate for `g` (`electorate_view`) **of at most `k`
    ///   members** (`electorate_routes::group_fits`, the routes' own test), where an electorate route carries the vote
    ///   (§227; §8.10's base cells), **or when the proposer already has a direct route of another kind** from this
    ///   node — a forwarding target or a pin (`ElectorateRoutes::direct_otherwise`, the routes' own test), which carries
    ///   the vote in one send. An electorate larger than `k` opens no route, and its unrouted vote was not shown cheaper
    ///   (§8.10's g > k cells, 2 618 against 8 003 first placed, 5 194 against 5 001 last placed), so a voter with no
    ///   direct route to its proposer keeps the group's scope there (#1003's review, round 2). In a full mesh every
    ///   member is a forwarding target, so an electorate of every node (`g = N > k = N − 1`) still votes `Individual`;
    ///   and the proposer's own listener always addresses its vote to itself, which stays local.
    ///
    /// A `Group` proposal on a plain `grp/` roster keeps the group's scope: no route opens for it (§227), and an
    /// unrouted `Individual` vote measured dearer than the group's scope on a low-in-degree group (§6.2, §8.10's no-route
    /// arms). The choice is the voter's own, from its own view: the proposer counts a vote whatever its scope
    /// (`collect_one_ballot`, `cross_propose_inner`), so a voter whose electorate view differs from the proposer's still
    /// has its vote counted.
    pub(crate) fn phase2_vote_scope(&self, scope: &SignalScope, proposer: &NodeId) -> SignalScope {
        #[cfg(test)]
        if TEST_VOTES_AT_PROPOSAL_SCOPE.pin().contains(&self.task_ctx.node_id.to_string()) { return scope.clone(); }
        let to_proposer = match scope {
            SignalScope::Cluster | SignalScope::Groups(_) => true,
            SignalScope::Group(g) => {
                #[cfg(test)]
                if TEST_VOTES_TO_PROPOSER_ON_PLAIN_GROUPS.pin().contains(&self.task_ctx.node_id.to_string()) { return SignalScope::Individual(proposer.clone()); }
                self.electorate_view(g).is_some_and(|d| {
                    *proposer == self.task_ctx.node_id // the proposer's own listener: a vote to itself is local
                        || crate::agent::electorate_routes::group_fits(d.members.len(), self.route_fanout())
                        || self.task_ctx.electorate_routes.direct_otherwise(proposer)
                })
            }
            SignalScope::Individual(_) => false,
        };
        if to_proposer { SignalScope::Individual(proposer.clone()) } else { scope.clone() }
    }

    /// `k` as the electorate routes resolve it: this node's resolved fan-out now (`resolved_fanout`).
    fn route_fanout(&self) -> usize {
        let cfg = &self.task_ctx.config;
        crate::config::resolved_fanout(cfg.gossip_fanout, cfg.max_active_connections, self.task_ctx.peers.len())
    }

    /// **Warms an electorate route to `proposer`** (#874 PR 3a, `docs/design/consensus-votes-individual.md` §8.2,
    /// deprecations §227), once its `PREPARE*` or `PROPOSE*` passed `electorate_admits` (and, under `[tls]`, its signer
    /// is the proposer it names: `decode_verify`). Only for a `Group(g)`
    /// proposal of a verified electorate (`electorate_view`; a group with none opens no route, and the `grp/{g}/` roster
    /// is never read here) whose members number no more than this node's resolved fan-out `k` (as resolved now: the entry keeps its slot if `k` later falls), from a member in this
    /// node's `peers` (`electorate_routes::route_wanted`). The set
    /// does the rest (`ElectorateRoutes::warm`): no entry for a forwarding target or a pin, at most `k` entries, and a
    /// writer spawned and pinged only when none is live — never into one that is backing off.
    ///
    /// **Verified electorates only** (maintainer's decision, 2026-12-16; deprecations §227). A plain group opens no route:
    /// the scope is a frame field outside the signed payload and `grp/` is not owner-signed, so an admitted member could
    /// re-scope a proposer's genuine `PREPARE` under a forged group naming any node; and no slot family helps, since a
    /// `PREPARE` carries no freshness (a genuine `leader/{g}` one replays for ever, to rotating forged members). A verified
    /// electorate's members are committed at genesis and certified, and the proposal names its digest, so this check —
    /// the group read from `electorate_view`, the proposer and this node in its members — is the binding that remains.
    /// Plain-group routes wait for proposals that carry a signed group and freshness.
    pub(crate) fn warm_electorate_route(&self, scope: &SignalScope, proposer: &NodeId) {
        let cfg = &self.task_ctx.config;
        if *proposer == self.task_ctx.node_id { return; }
        let SignalScope::Group(group) = scope else { return };
        let peers = &self.task_ctx.peers;
        let k = self.route_fanout();
        let Some(d) = self.electorate_view(group) else { return };
        let (g, member) = (d.members.len(), d.contains(proposer));
        let in_peers = peers.pin().contains_key(proposer);
        if !crate::agent::electorate_routes::route_wanted(g, k, member, in_peers) { return; }
        let t = &self.task_ctx;
        // The measurement's hook (§8.6): a forced cap on this node's route set, `0` for the arm with no routes.
        #[cfg(test)]
        let cap = TEST_ROUTE_CAP.pin().get(&t.node_id.to_string()).copied().unwrap_or(k);
        #[cfg(not(test))]
        let cap = k;
        #[cfg(test)]
        let tally = crate::agent::tasks::send_tally::for_node(&t.node_id);
        let _warm = t.electorate_routes.warm(proposer, cap, || {
            // As `connect_peer`'s warm-up: spawn the writer and hand it a `Ping` so it dials now, during the
            // proposer's phase 1, ahead of the votes. Best effort: a full queue or a stopping node skips it.
            if let Some(tx) = mycelium_core::writer::get_or_spawn_writer(
                proposer,
                t.electorate_routes.peer_writers(),
                t.hot.writer_depth(),
                std::time::Duration::from_secs(t.hot.reconnect_backoff_secs(cfg.reconnect_backoff_secs)),
                &mycelium_core::writer::WriterTiming::from_config(cfg).counting_bounds(&t.transport_bounds),
                &t.shutdown_tx,
                &t.kv_state.dropped_frames,
                t.tls.get().cloned(),
                t.gossip_txs.unsent(),
            ) {
                let ping = mycelium_core::codec::wire_to_bytes(&crate::framing::WireMessage::Ping {
                    sender: t.node_id.clone(),
                    known_peers: Vec::new(),
                });
                let _verdict = tx.try_send_counted("writer/route-ping", ping);
                // A warm-up `Ping` the writer took: one send in the measurement (§8.6).
                #[cfg(test)]
                if matches!(_verdict, mycelium_core::sim_seam::ChanVerdict::Sent)
                    && let Some(tally) = &tally
                {
                    tally.count(&format!("ping|route|{proposer}"));
                }
            }
        });
        #[cfg(test)]
        if let Some(tally) = &tally { tally.count(&format!("warm|{_warm:?}|{proposer}")); }
    }

    // ── P2: electorate groups (`docs/design/consensus-electorate.md` §8) ─────────────────────────

    /// The verified electorate for `group`: the highest genesis attempt whose committed record is well formed and
    /// whose certificate — the signed votes of **every** member it names, at one ballot — verifies. Adopted only
    /// through the gate, so a node whose acceptor touched a later attempt never adopts an earlier one (round 4,
    /// finding 3). A record that does not verify is refused and counted ([`crate::electorate_records_refused`]); one
    /// whose certificate has not arrived yet is simply not adopted yet. Membership is fixed at genesis: once
    /// adopted, a later attempt is adopted only by a node that never adopted, never voted for, this one.
    pub(crate) fn electorate_view(&self, group: &str) -> Option<Arc<ElectorateDecl>> {
        use crate::agent::electorate::{already_refused, cached, cert_key, check_genesis, genesis_slot, note_refused, refresh_records};
        refresh_records(&self.task_ctx);
        let cur = cached(&self.task_ctx, group);
        let have = cur.as_ref().map_or(0, |d| d.epoch);
        let top = self.task_ctx.electorate_epochs_known.pin().get(group).copied().unwrap_or(0);
        for epoch in (have + 1..=top).rev() {
            let slot = genesis_slot(group, epoch);
            let Some(raw) = self.get(&format!("{}{}", consensus_ns::COMMITTED, slot)) else { continue };
            let digest = value_digest(&raw);
            let Some(next) = ElectorateDecl::decode(&raw).filter(|d| d.epoch == epoch) else {
                note_refused(&self.task_ctx, &slot, &digest, "the record does not decode as a genesis of this epoch");
                continue;
            };
            if let Err(e) = check_genesis(group, &next) {
                note_refused(&self.task_ctx, &slot, &digest, &format!("the record is not a well-formed genesis: {e}"));
                continue;
            }
            // A member with no `[persistence]` never adopts — refused by name and counted (`acceptor_guard`, detection
            // 1), before the certificate is verified (#605's review, finding 2: this runs on every proposal for the group).
            if crate::agent::acceptor_guard::refuse_adoption_without_persistence(&self.task_ctx, &next) {
                return cur;
            }
            // A certificate already refused is not verified again (round 2, finding 5): keyed by the record and the
            // certificate's own bytes, so a genuine certificate arriving later is still checked.
            let Some(cert) = self.get(&cert_key(group, epoch)) else { continue };
            let key = xor_digests(&digest, &value_digest(&cert));
            if already_refused(&self.task_ctx, &slot, &key) { continue; }
            if !self.certificate_holds(&slot, &digest, &cert, &next.members, next.members.len()) {
                note_refused(&self.task_ctx, &slot, &key, "its certificate does not verify");
                continue;
            }
            if !self.adopt_through_gate(group, epoch) {
                return cur; // this node touched a later attempt: it never adopts this one
            }
            let next = Arc::new(next);
            let adopted = Arc::clone(&next);
            self.task_ctx.electorates.pin().compute(Arc::from(group), |existing| match existing {
                Some((_, e)) if e.epoch >= adopted.epoch => papaya::Operation::Abort(()),
                _ => papaya::Operation::Insert(Arc::clone(&adopted)),
            });
            // A member whose memory holds nothing for the genesis it adopted is warned once (detection 2).
            crate::agent::acceptor_guard::check_memory_for(&self.task_ctx, &next);
            return cached(&self.task_ctx, group);
        }
        cur
    }

    /// `group`'s verified retirement: its committed record (`electorate/{group}/retire`) names this electorate's
    /// epoch and a successor, and its certificate — signed votes of a strict majority of the electorate, at one
    /// ballot — verifies. Cached once verified.
    pub(crate) fn retirement_view(&self, group: &str) -> Option<Arc<Retirement>> {
        use crate::agent::electorate::{already_refused, note_refused, refresh_records, retire_cert_key, retire_slot, valid_group};
        if let Some(r) = self.task_ctx.electorate_retired.pin().get(group) { return Some(Arc::clone(r)); }
        refresh_records(&self.task_ctx);
        if !self.task_ctx.electorate_retire_known.pin().contains(group) { return None; }
        let d = self.electorate_view(group)?;
        let slot = retire_slot(group);
        let raw = self.get(&format!("{}{}", consensus_ns::COMMITTED, slot))?;
        let digest = value_digest(&raw);
        let Some(r) = Retirement::decode(&raw) else {
            note_refused(&self.task_ctx, &slot, &digest, "the record does not decode as a retirement");
            return None;
        };
        if r.group != group || r.epoch != d.epoch || !valid_group(&r.successor) || r.successor == group {
            note_refused(&self.task_ctx, &slot, &digest, "the retirement does not match the electorate it retires");
            return None;
        }
        let cert = self.get(&retire_cert_key(group))?;
        let key = xor_digests(&digest, &value_digest(&cert));
        if already_refused(&self.task_ctx, &slot, &key) { return None; }
        if !self.certificate_holds(&slot, &digest, &cert, &d.members, d.quorum()) {
            note_refused(&self.task_ctx, &slot, &key, "its certificate does not verify");
            return None;
        }
        let r = Arc::new(r);
        self.task_ctx.electorate_retired.pin().insert(Arc::from(group), Arc::clone(&r));
        Some(r)
    }

    /// The verified completion of `group`'s carry from `predecessor`: its committed record
    /// (`electorate/{group}/carried/{predecessor}`) names this electorate's epoch, and its certificate — signed
    /// votes of a strict majority of `group`, at one ballot — verifies. Cached once verified.
    pub(crate) fn completion_view(&self, group: &str, predecessor: &str) -> Option<Arc<Completion>> {
        use crate::agent::electorate::{already_refused, carried_cert_key, carried_slot, migration_key, note_refused, refresh_records};
        let mkey = migration_key(group, predecessor);
        if let Some(c) = self.task_ctx.electorate_completed.pin().get(mkey.as_str()) { return Some(Arc::clone(c)); }
        refresh_records(&self.task_ctx);
        if !self.task_ctx.electorate_carried_known.pin().contains(mkey.as_str()) { return None; }
        let d = self.electorate_view(group)?;
        if !d.predecessors.contains(predecessor) { return None; }
        let slot = carried_slot(group, predecessor);
        let raw = self.get(&format!("{}{}", consensus_ns::COMMITTED, slot))?;
        let digest = value_digest(&raw);
        let Some(c) = Completion::decode(&raw) else {
            note_refused(&self.task_ctx, &slot, &digest, "the record does not decode as a completion");
            return None;
        };
        if c.group != group || c.predecessor != predecessor || c.epoch != d.epoch {
            note_refused(&self.task_ctx, &slot, &digest, "the completion does not match the electorate it completes");
            return None;
        }
        let cert = self.get(&carried_cert_key(group, predecessor))?;
        let key = xor_digests(&digest, &value_digest(&cert));
        if already_refused(&self.task_ctx, &slot, &key) { return None; }
        if !self.certificate_holds(&slot, &digest, &cert, &d.members, d.quorum()) {
            note_refused(&self.task_ctx, &slot, &key, "its certificate does not verify");
            return None;
        }
        let c = Arc::new(c);
        self.task_ctx.electorate_completed.pin().insert(Arc::from(mkey.as_str()), Arc::clone(&c));
        Some(c)
    }

    /// The verified drop of `predecessor` by `group` (`electorate/{group}/drop/{predecessor}`): its record names
    /// this electorate's epoch, and its certificate — signed votes of a strict majority of `group` — verifies. A drop
    /// is **void** while a retirement of `predecessor` to `group` is visible: the two can race within gossip lag,
    /// and then the retirement stands and `group` carries after all (design record §8.3).
    pub(crate) fn drop_view(&self, group: &str, predecessor: &str) -> Option<Arc<PredecessorDrop>> {
        use crate::agent::electorate::{already_refused, drop_cert_key, drop_slot, migration_key, note_refused, refresh_records};
        if self.retirement_view(predecessor).is_some_and(|r| r.successor == group) { return None; }
        let mkey = migration_key(group, predecessor);
        if let Some(d) = self.task_ctx.electorate_drops.pin().get(mkey.as_str()) { return Some(Arc::clone(d)); }
        refresh_records(&self.task_ctx);
        if !self.task_ctx.electorate_dropped_known.pin().contains(mkey.as_str()) { return None; }
        let d = self.electorate_view(group)?;
        if !d.predecessors.contains(predecessor) { return None; }
        let slot = drop_slot(group, predecessor);
        let raw = self.get(&format!("{}{}", consensus_ns::COMMITTED, slot))?;
        let digest = value_digest(&raw);
        let Some(dr) = PredecessorDrop::decode(&raw) else {
            note_refused(&self.task_ctx, &slot, &digest, "the record does not decode as a drop");
            return None;
        };
        if dr.group != group || dr.predecessor != predecessor || dr.epoch != d.epoch {
            note_refused(&self.task_ctx, &slot, &digest, "the drop does not match the electorate it belongs to");
            return None;
        }
        let cert = self.get(&drop_cert_key(group, predecessor))?;
        let key = xor_digests(&digest, &value_digest(&cert));
        if already_refused(&self.task_ctx, &slot, &key) { return None; }
        if !self.certificate_holds(&slot, &digest, &cert, &d.members, d.quorum()) {
            note_refused(&self.task_ctx, &slot, &key, "its certificate does not verify");
            return None;
        }
        let dr = Arc::new(dr);
        self.task_ctx.electorate_drops.pin().insert(Arc::from(mkey.as_str()), Arc::clone(&dr));
        Some(dr)
    }

    /// Where predecessor `p` of `d` stands here: retired to `d` (the retirement visible, or its proof — a verified
    /// completion), retired elsewhere, dropped by `d`, or not yet visible.
    fn predecessor_state(&self, d: &ElectorateDecl, p: &str) -> PredecessorState {
        if self.completion_view(&d.group, p).is_some() { return PredecessorState::Complete; }
        match self.retirement_view(p) {
            Some(r) if r.successor == d.group => PredecessorState::Retired,
            Some(r) => if self.drop_view(&d.group, p).is_some() { PredecessorState::Dropped } else { PredecessorState::Elsewhere(r.successor.clone()) },
            None => if self.drop_view(&d.group, p).is_some() { PredecessorState::Dropped } else { PredecessorState::Waiting },
        }
    }

    /// **Whether the successor `d` may decide at all** (successor first; design record §8.3): every predecessor it
    /// names has a verified retirement to it visible here — or its proof, a verified completion — or was dropped.
    /// `Err` names the first one this node is still waiting for. Fail closed: until then `d` decides nothing, at the
    /// proposer's door and at every acceptor.
    pub(crate) fn successor_ready(&self, d: &ElectorateDecl) -> Result<(), String> {
        for p in &d.predecessors {
            match self.predecessor_state(d, p) {
                PredecessorState::Complete | PredecessorState::Retired | PredecessorState::Dropped => {}
                PredecessorState::Elsewhere(to) => return Err(format!(
                    "{} names {p} as a predecessor, but {p} retired to {to} — drop it (drop_predecessor) to go on without it", d.group)),
                PredecessorState::Waiting => return Err(format!(
                    "{} is waiting for its predecessor {p}'s retirement to it (not visible here yet)", d.group)),
            }
        }
        Ok(())
    }

    /// A predecessor that retired to `d` whose carry is **not complete** here, as a refusal — what stops `d`
    /// deciding outside the carry set (the proposer's door and every acceptor). `None` when every predecessor
    /// retired to `d` has its completion.
    pub(crate) fn incomplete_carry(&self, d: &ElectorateDecl) -> Option<String> {
        d.predecessors.iter().find(|p| self.predecessor_state(d, p) == PredecessorState::Retired).map(|p| format!(
            "{} is carrying from {p} and the carry is not complete here — complete the migration from a member of {} \
             (complete_migration, or POST /gateway/govern/electorate {{\"group\": \"{}\", \"complete\": true}})",
            d.group, d.group, d.group))
    }

    /// **Whether `d` may retire** (review of #606, finding 1): every predecessor it names is complete or dropped here —
    /// a retirement not visible here counts as incomplete — so its successor never enumerates `d` while a predecessor's
    /// values are still only in that predecessor. Checked at the proposer's door and by every acceptor **at the
    /// prepare**, before it closes.
    pub(crate) fn retirable(&self, d: &ElectorateDecl) -> Result<(), String> {
        for p in &d.predecessors {
            match self.predecessor_state(d, p) {
                PredecessorState::Complete | PredecessorState::Dropped => {}
                PredecessorState::Retired => return Err(self.incomplete_carry(d).unwrap_or_default()),
                PredecessorState::Elsewhere(to) => return Err(format!(
                    "{} cannot retire: its predecessor {p} retired to {to} — drop it first", d.group)),
                PredecessorState::Waiting => return Err(format!(
                    "{} cannot retire: its predecessor {p}'s retirement to it is not visible here — complete the carry, or \
                     drop {p} if it will never retire", d.group)),
            }
        }
        Ok(())
    }

    /// Whether some successor declared here names `group` among its predecessors, is not itself retired and has not
    /// dropped `group` — what an acceptor requires of a retirement's **prepare**, which carries no value naming the
    /// successor, before it closes the group.
    fn has_live_successor_naming(&self, group: &str) -> bool {
        crate::agent::electorate::groups_with_records(&self.task_ctx).iter().any(|g| {
            self.electorate_view(g).is_some_and(|s| s.predecessors.contains(group))
                && self.retirement_view(g).is_none() && self.drop_view(g, group).is_none()
        })
    }

    /// The four records a successor member needs of a retired predecessor after the predecessor is gone — its
    /// genesis and retirement, each with its certificate — and the completion's own record and certificate, handed
    /// to the WAL with `append_sync` (review of #606, finding 4): they reach a successor member by gossip, appended
    /// under the default `Async` mode; a crash before they reached its disk, with the predecessor gone, would leave
    /// the successor unable to show its readiness. Whatever is not here yet is left to the completion's proof.
    pub(crate) async fn sync_migration_records(&self, c: &Completion) -> bool {
        use crate::agent::electorate::{carried_cert_key, carried_slot, cert_key, genesis_slot, retire_cert_key, retire_slot};
        let Some(wal) = self.task_ctx.wal.get() else { return true };
        let keys = [
            format!("{}{}", consensus_ns::COMMITTED, genesis_slot(&c.predecessor, c.predecessor_epoch)),
            cert_key(&c.predecessor, c.predecessor_epoch),
            format!("{}{}", consensus_ns::COMMITTED, retire_slot(&c.predecessor)),
            retire_cert_key(&c.predecessor),
            format!("{}{}", consensus_ns::COMMITTED, carried_slot(&c.group, &c.predecessor)),
            carried_cert_key(&c.group, &c.predecessor),
        ];
        for key in keys {
            let Some((value, timestamp)) = self.task_ctx.kv_state.store.pin().get(key.as_str())
                .and_then(|e| e.data.clone().map(|v| (v, e.timestamp))) else { continue };
            let entry = crate::framing::SyncEntry { key: Arc::from(key.as_str()), value, timestamp, is_tombstone: false };
            if let Err(e) = wal.append_sync(entry).await {
                tracing::error!(group = %c.group, predecessor = %c.predecessor, error = %e,
                    "consensus: a migration record did not reach stable storage");
                return false;
            }
        }
        true
    }

    /// **Whether `d` may decide any slot** (migration step 4): every predecessor has retired to it and every carry
    /// is complete.
    pub(crate) fn migration_complete(&self, d: &ElectorateDecl) -> Result<(), String> {
        self.successor_ready(d)?;
        match self.incomplete_carry(d) { Some(why) => Err(why), None => Ok(()) }
    }

    /// Whether a retirement `r` names a successor declared here that names `r.group` among its predecessors, is
    /// not itself retired and has not dropped `r.group` (successor first). `Err` says which is missing.
    fn successor_names(&self, r: &Retirement) -> Result<(), String> {
        match self.electorate_view(&r.successor) {
            None => Err(format!("successor {} has no electorate visible here yet — it is declared first, naming {}",
                r.successor, r.group)),
            Some(s) if !s.predecessors.contains(&r.group) => Err(format!("successor {} does not name {} among its predecessors",
                r.successor, r.group)),
            Some(_) if self.retirement_view(&r.successor).is_some() => Err(format!("successor {} is itself retired", r.successor)),
            Some(_) if self.drop_view(&r.successor, &r.group).is_some() => Err(format!(
                "successor {} has dropped {}: it no longer carries from it", r.successor, r.group)),
            Some(_) => Ok(()),
        }
    }

    /// Whether a retirement of `d` that says `passes` about the fleet's default agrees with what this node sees:
    /// passed exactly when `d` holds it, and then `d` is itself live (not retired). Uniqueness is **not** required
    /// (review of #606, finding 3): two live holders, declared within gossip lag, are merged exactly by each
    /// retiring into one successor, so the merge must be able to start.
    fn default_passes(&self, d: &ElectorateDecl, passes: bool) -> Result<(), String> {
        let holds = crate::agent::electorate::holds_default(&self.task_ctx, d);
        if holds != passes {
            return Err(if holds {
                format!("the retirement does not pass the fleet's exclusive default, which {} holds", d.group)
            } else {
                format!("the retirement passes the fleet's exclusive default, which {} does not hold", d.group)
            });
        }
        if holds && self.retirement_view(&d.group).is_some() {
            return Err(format!("{} held the fleet's exclusive default and is already retired", d.group));
        }
        Ok(())
    }

    /// Whether `d` may decide the drop of predecessor `p` (`electorate/{d}/drop/{p}`), and `dr` — when a value is
    /// given — is exactly that: `p` is a predecessor of `d` that has not retired to `d`.
    /// **The drop rule** (the review of #606, round 2, A): a drop is admitted only for a predecessor that cannot
    /// retire into `d` any more — its verified retirement to *another* successor is visible here — unless the value
    /// carries the operator's `force` assertion (the predecessor's majority is gone for good), in which case it is
    /// admitted while no retirement to `d` is visible. A prepare (no value) is admitted when either could follow.
    pub(crate) fn drop_acceptable(&self, d: &ElectorateDecl, p: &str, dr: Option<&PredecessorDrop>) -> Result<(), String> {
        if !d.predecessors.contains(p) { return Err(format!("{p} is not a predecessor of {}", d.group)); }
        let retired_elsewhere = match self.retirement_view(p) {
            Some(r) if r.successor == d.group => return Err(format!("{p} has retired to {}: it is carried, not dropped", d.group)),
            Some(_) => true,
            None => false,
        };
        match dr {
            Some(dr) if dr.group != d.group || dr.predecessor != p || dr.epoch != d.epoch =>
                Err("a drop's value does not drop this predecessor".to_string()),
            Some(dr) if !dr.force && !retired_elsewhere => Err(format!(
                "{p} may still retire into {}: no retirement of {p} to another successor is visible here — a drop needs one, \
                 or the operator's `force` assertion that {p}'s majority is gone for good (outside the protocol's guarantee)",
                d.group)),
            _ => Ok(()),
        }
    }

    /// Whether a carry ballot into `d` from predecessor `p` for `slot` may run (migration step 3): `p` is a
    /// predecessor of `d` whose retirement to `d` is visible here, and the slot names no group.
    fn carry_admissible(&self, d: &ElectorateDecl, p: &str, slot: &str) -> Result<(), String> {
        if !d.predecessors.contains(p) { return Err(format!("{p} is not a predecessor of {}", d.group)); }
        if crate::agent::electorate::slot_names_group(slot).is_some() {
            return Err(format!("slot {slot} names a group and is never carried"));
        }
        match self.retirement_view(p) {
            Some(r) if r.successor == d.group => Ok(()),
            Some(r) => Err(format!("{p} retired to {}, not {}", r.successor, d.group)),
            None => Err(format!("{} is waiting for its predecessor {p}'s retirement to it (not visible here yet)", d.group)),
        }
    }

    /// Whether `d` may decide the completion of its carry from `p` (migration step 4), and `c` — when a value is
    /// given — completes exactly that: `p` is a predecessor retired to `d`, and `c` names `d`, its epoch and `p`.
    fn completion_acceptable(&self, d: &ElectorateDecl, p: &str, c: Option<&Completion>) -> Result<(), String> {
        if !d.predecessors.contains(p) { return Err(format!("{p} is not a predecessor of {}", d.group)); }
        let r = match self.retirement_view(p) {
            Some(r) if r.successor == d.group => r,
            Some(r) => return Err(format!("{p} retired to {}, not {}", r.successor, d.group)),
            None => return Err(format!("{}'s carry from {p} cannot complete: {p}'s retirement to it is not visible here", d.group)),
        };
        match c {
            Some(c) if c.group != d.group || c.predecessor != p || c.epoch != d.epoch =>
                Err("a completion's value does not complete this carry".to_string()),
            // The proof later replaces the retirement (review round 2, C): what it copies must be what the retirement says.
            Some(c) if c.passes_default != r.passes_default || c.predecessor_epoch != r.epoch =>
                Err(format!("a completion's value does not match {p}'s retirement (passes_default {}, epoch {})", r.passes_default, r.epoch)),
            _ => Ok(()),
        }
    }

    /// **Whose slot is it** (review round 2, D): `Ok(true)` when `group` may decide `slot`, `Ok(false)` when the slot
    /// is another group's or the cluster's (not `group`'s — nothing to carry), `Err` when that cannot be told here
    /// (the fleet's default cannot be named: two live holders, or a holder's successor not visible) — a carry stops
    /// there, named, rather than skipping.
    pub(crate) fn slot_home(&self, slot: &str, group: &str) -> Result<bool, String> {
        use crate::agent::electorate::{exclusive_electorate, is_fleet_exclusive_slot, slot_names_group};
        if let Some(named) = slot_names_group(slot) { return Ok(named == group); }
        if is_fleet_exclusive_slot(slot) {
            return match exclusive_electorate(&self.task_ctx) {
                Ok(Some(g)) => Ok(g == group),
                Ok(None) => Ok(false),
                Err(e) => Err(e),
            };
        }
        Ok(true)
    }

    /// The highest genesis attempt of `group` this node's acceptor promised or accepted, from its memory (which
    /// survives a restart), and the highest one it accepted a readable value for — with the digest of what it
    /// holds (the decision envelope, as accepted).
    pub(crate) fn pending_genesis(&self, group: &str) -> (u64, Option<(ElectorateDecl, [u8; 32])>) {
        let mut touched = 0;
        let mut pending: Option<(ElectorateDecl, [u8; 32])> = None;
        for (slot, s) in self.task_ctx.consensus_accepted.pin().iter() {
            let Some((g, epoch)) = crate::agent::electorate::parse_genesis_slot(slot) else { continue };
            if g != group || (s.promised == 0 && s.accepted.is_none()) { continue; }
            touched = touched.max(epoch);
            if let Some((_, a)) = &s.accepted
                && let Some(d) = raw_accepted(a).and_then(|v| ElectorateDecl::decode(&v))
                && pending.as_ref().is_none_or(|(p, _)| p.epoch < epoch) {
                    pending = Some((d, a.digest()));
                }
        }
        (touched, pending)
    }

    /// Adopts genesis attempt `epoch` of `group` through the gate: refused when this node's acceptor touched a
    /// later attempt; waits out a genesis claim in flight, so a claim and an adoption are ordered on one key.
    fn adopt_through_gate(&self, group: &str, epoch: u64) -> bool {
        let durable = self.pending_genesis(group).0;
        let fences = self.task_ctx.electorate_fences.pin();
        loop {
            let r = fences.compute(Arc::from(group), |cur| {
                let s = cur.map(|(_, v)| *v).unwrap_or_default();
                if s.opening > 0 { papaya::Operation::Abort(true) }
                else if s.touched.max(durable) > epoch { papaya::Operation::Abort(false) }
                else { papaya::Operation::Insert(FenceState { adopted: s.adopted.max(epoch), ..s }) }
            });
            match r {
                papaya::Compute::Aborted(true) => std::thread::yield_now(),
                papaya::Compute::Aborted(false) => return false,
                _ => return true,
            }
        }
    }

    /// Whether this node touched a genesis attempt of `group` without adopting an electorate — an electorate in
    /// formation. A lookup on the hot path of every untagged proposal: the gate key's `touched` (seeded at start by
    /// `prewarm_genesis_touched`, raised by every genesis claim), and the first attempt's acceptor memory.
    fn forming(&self, group: &str) -> bool {
        self.task_ctx.electorate_fences.pin().get(group).is_some_and(|s| s.touched > 0)
            || self.task_ctx.consensus_accepted.pin().get(crate::agent::electorate::genesis_slot(group, 1).as_str())
                .is_some_and(|s| s.promised > 0 || s.accepted.is_some())
    }

    /// Whether this node's acceptor durably closed `group`: it promised (or accepted) the group's retirement, or
    /// holds the verified retirement. Read inside the gate's `compute`, so it must stay a pure read.
    fn durably_closed(&self, group: &str) -> bool {
        let slot = crate::agent::electorate::retire_slot(group);
        self.task_ctx.consensus_accepted.pin().get(slot.as_str()).is_some_and(|s| s.promised > 0 || s.accepted.is_some())
            || self.task_ctx.electorate_retired.pin().contains_key(group)
    }

    /// Whether `group` is closed here — retired, or its retirement promised by this node's acceptor.
    fn closed(&self, group: &str) -> bool {
        let _ = self.retirement_view(group); // verifies (and caches) a retirement that has arrived
        self.task_ctx.electorate_fences.pin().get(group).is_some_and(|s| s.closed || s.closing > 0) || self.durably_closed(group)
    }

    /// Why `group` is closed, for a refusal.
    fn closed_detail(&self, group: &str) -> String {
        match self.retirement_view(group) {
            Some(r) => format!("electorate group {group} is retired; its successor is {}", r.successor),
            None => format!("electorate group {group} is closing: this node promised its retirement"),
        }
    }

    /// **Claim through the gate** (round 2 of #601's review, finding 1; made retry-safe in round 3, finding 5;
    /// round 4). The `compute` on the group's key only **decides**; the claim runs after it committed, with
    /// nothing inside a closure papaya may re-run:
    ///
    /// - `Ordinary` passes while the group is not closed and this node holds `epoch` as its adopted electorate (a
    ///   superseding genesis adopted since the door ends the proposal, by name), and registers itself as **in
    ///   flight** on the key; the claim runs, then the registration is released (a drop guard).
    /// - `Retire` closes the group only when **no** ordinary claim is in flight (it yields and retries otherwise),
    ///   then claims. So every ordinary claim either completed before the close or is refused after it — the order
    ///   the close and the manifests rest on (design record §8.3). Afterwards the key keeps only what is durable: a
    ///   claim the acceptor refused promised nothing, and leaves the group open (round 4, finding 4).
    /// - `Genesis(e)` passes while this node adopted no electorate for the group and touched no later attempt,
    ///   registered as opening (an adoption waits it out); afterwards it records `e` as touched **only if** the
    ///   acceptor now holds a promise or acceptance for it — a claim the acceptor refused promised nothing and
    ///   raises nothing (round 4, finding 4).
    ///
    /// An `Ordinary` or `Retire` claim also **tags the slot with the group** in the acceptor memory
    /// ([`AcceptorSlot::groups`]), before the caller persists the record — what a manifest enumerates.
    ///
    /// `None` when the gate refused (nothing was claimed); otherwise what `claim` returned.
    pub(crate) fn claim_gated<T>(&self, gate: Option<&Gate>, claim: impl FnOnce() -> T) -> Option<T> {
        let Some(g) = gate else { return Some(claim()) };
        let fences = self.task_ctx.electorate_fences.pin();
        match g.kind {
            GateKind::Retire => {
                loop {
                    let raised = fences.compute(Arc::clone(&g.group), |cur| {
                        let s = cur.map(|(_, v)| *v).unwrap_or_default();
                        if s.inflight > 0 { papaya::Operation::Abort(()) }
                        else { papaya::Operation::Insert(FenceState { closed: true, closing: s.closing + 1, ..s }) }
                    });
                    if !matches!(raised, papaya::Compute::Aborted(())) { break; }
                    std::thread::yield_now();
                }
                tag_slot_group(&self.task_ctx.consensus_accepted, &g.slot, &g.group);
                let out = claim();
                let durable = self.durably_closed(&g.group);
                fences.compute(Arc::clone(&g.group), |cur| {
                    let s = cur.map(|(_, v)| *v).unwrap_or_default();
                    let closing = s.closing.saturating_sub(1);
                    papaya::Operation::<FenceState, ()>::Insert(FenceState { closed: durable || closing > 0, closing, ..s })
                });
                Some(out)
            }
            GateKind::Genesis(epoch) => {
                let durable = self.pending_genesis(&g.group).0;
                let entered = fences.compute(Arc::clone(&g.group), |cur| {
                    let s = cur.map(|(_, v)| *v).unwrap_or_default();
                    if s.adopted > 0 || s.touched.max(durable) > epoch { papaya::Operation::Abort(()) }
                    else { papaya::Operation::Insert(FenceState { opening: s.opening + 1, ..s }) }
                });
                if matches!(entered, papaya::Compute::Aborted(())) { return None; }
                let out = claim();
                let slot = crate::agent::electorate::genesis_slot(&g.group, epoch);
                let holds = self.task_ctx.consensus_accepted.pin().get(slot.as_str())
                    .is_some_and(|s| s.promised > 0 || s.accepted.is_some());
                fences.compute(Arc::clone(&g.group), |cur| {
                    let s = cur.map(|(_, v)| *v).unwrap_or_default();
                    let touched = if holds { s.touched.max(epoch) } else { s.touched };
                    papaya::Operation::<FenceState, ()>::Insert(FenceState { opening: s.opening.saturating_sub(1), touched, ..s })
                });
                Some(out)
            }
            GateKind::Ordinary => {
                let entered = fences.compute(Arc::clone(&g.group), |cur| {
                    let s = cur.map(|(_, v)| *v).unwrap_or_default();
                    let closed = s.closed || s.closing > 0 || self.durably_closed(&g.group);
                    let current = crate::agent::electorate::cached(&self.task_ctx, &g.group).map(|d| d.epoch) == Some(g.epoch);
                    if closed || !current { papaya::Operation::Abort(()) }
                    else { papaya::Operation::Insert(FenceState { inflight: s.inflight + 1, ..s }) }
                });
                if matches!(entered, papaya::Compute::Aborted(())) { return None; }
                let _leave = InFlight { fences: &self.task_ctx.electorate_fences, group: &g.group };
                tag_slot_group(&self.task_ctx.consensus_accepted, &g.slot, &g.group);
                Some(claim())
            }
        }
    }

    /// **Where an acceptance claimed through `gate` is made** — what the claim keeps beside it in memory (CR30):
    /// the gate's electorate group, or none. Kept by every node from 2.41.0, whatever
    /// `GossipConfig::consensus_record_acceptance_group` says; that switch decides whether it reaches the durable
    /// record ([`acceptor_record`](Self::acceptor_record)) and whether this node's own carry asks for it
    /// ([`asks_tagged`](Self::asks_tagged)).
    pub(crate) fn made_in(&self, gate: Option<&Gate>) -> MadeIn {
        gate.map_or(MadeIn::NoGroup, |g| MadeIn::Group(Arc::clone(&g.group)))
    }

    /// **`group` and every ancestor of it this node can name**: its predecessors, theirs, and so on, each read from
    /// an electorate this node holds verified ([`electorate_view`](Self::electorate_view)) — what
    /// [`carry_hears`] takes as the groups whose acceptances a carry into `group` may set aside. Nothing is
    /// guessed: an ancestor whose own electorate is not visible here is named (its descendant's genesis names it)
    /// and its predecessors are not, so a report naming one of those is outside the lineage and the carry hears
    /// everything. Bounded at [`LINEAGE_CAP`] groups.
    pub(crate) fn lineage(&self, group: &str) -> Vec<Arc<str>> {
        let mut named: Vec<Arc<str>> = vec![Arc::from(group)];
        let mut at = 0;
        while at < named.len() && named.len() < LINEAGE_CAP {
            if let Some(d) = self.electorate_view(&named[at]) {
                for p in &d.predecessors {
                    if named.len() < LINEAGE_CAP && !named.iter().any(|n| &**n == p.as_str()) { named.push(Arc::from(p.as_str())); }
                }
            }
            at += 1;
        }
        named
    }

    /// Whether this node's carry ballots ask where each reported acceptance was made
    /// ([`ConsensusMsg::CarryPrepareTagged`]) and decide by it ([`carry_hears`]):
    /// `GossipConfig::consensus_record_acceptance_group`. Off (the default in 2.41.0), a carry is the 2.40.0 carry,
    /// message for message.
    pub(crate) fn asks_tagged(&self) -> bool {
        self.task_ctx.config.consensus_record_acceptance_group
    }

    /// This node's durable acceptor record for `state`. While the node does not write an acceptance's group
    /// (`consensus_record_acceptance_group` off) the record is the 2.40.0 shape, so the group — known in memory —
    /// is unknown after the next start. That holds for a group read back from a `0x05` record written while the
    /// switch was on, too: the record it is next written to is the older shape, **and the group is then gone for
    /// good**, while memory keeps it until the next start.
    pub(crate) fn acceptor_record(&self, state: &AcceptorSlot) -> Bytes {
        if self.task_ctx.config.consensus_record_acceptance_group || state.made_in == MadeIn::Unknown {
            encode_acceptor(state)
        } else {
            encode_acceptor(&AcceptorSlot { made_in: MadeIn::Unknown, ..state.clone() })
        }
    }

    /// Closes the retired electorate `d` for good on this node — through the gate, after any ordinary claim in
    /// flight — and puts its retirement (record and certificate) on stable storage, so a restart still finds the
    /// group closed. What a member does before it reports a manifest to a successor. `false` when the retirement
    /// did not reach the disk: the member then reports nothing.
    pub(crate) async fn close_for_carry(&self, d: &ElectorateDecl) -> bool {
        use crate::agent::electorate::{retire_cert_key, retire_slot};
        // A node that forgot what it accepted reports nothing: an empty manifest would say that it accepted nothing (`acceptor_guard`, detection 4).
        if crate::agent::acceptor_guard::may_vote(&self.task_ctx).is_err() { return false; }
        if self.retirement_view(&d.group).is_none() { return false; }
        let slot: Arc<str> = Arc::from(retire_slot(&d.group).as_str());
        let gate = Gate { group: Arc::from(d.group.as_str()), slot: Arc::clone(&slot), epoch: d.epoch, kind: GateKind::Retire };
        let _ = self.claim_gated(Some(&gate), || ());
        let Some(wal) = self.task_ctx.wal.get() else { return true };
        for key in [format!("{}{}", consensus_ns::COMMITTED, slot), retire_cert_key(&d.group)] {
            let Some((value, timestamp)) = self.task_ctx.kv_state.store.pin().get(key.as_str())
                .and_then(|e| e.data.clone().map(|v| (v, e.timestamp))) else { return false };
            let entry = crate::framing::SyncEntry { key: Arc::from(key.as_str()), value, timestamp, is_tombstone: false };
            if let Err(e) = wal.append_sync(entry).await {
                tracing::error!(group = %d.group, error = %e, "consensus: a retirement did not reach stable storage; not reporting");
                return false;
            }
        }
        true
    }

    /// This node's whole manifest for `group`: every slot its acceptor memory tags with the group, except slots
    /// that name a group (never carried), with its state — read after [`close_for_carry`](Self::close_for_carry).
    pub(crate) fn local_manifest(&self, group: &str) -> Vec<ManifestEntry> {
        self.manifest_entries(group, None, usize::MAX, usize::MAX).0
    }

    /// One page of this node's manifest for `group`: the entries after `after`, in slot order, at most
    /// `max_entries` and about `max_bytes` of values; `true` when nothing follows. A value over
    /// [`MANIFEST_INLINE_CAP`], or one this node holds only by digest, travels by digest — resolved here from a
    /// decision record when one is held.
    fn manifest_entries(&self, group: &str, after: Option<&str>, max_entries: usize, max_bytes: usize) -> (Vec<ManifestEntry>, bool) {
        // Untagged slots are reported too (review of #606, finding 2): a slot claimed by a 2.32.0 node, before the tag
        // existed, may well be the retired group's; over-reporting is safe, and the completer skips a slot that is not
        // the successor's to decide at all.
        let mut slots: Vec<(Arc<str>, AcceptorSlot)> = self.task_ctx.consensus_accepted.pin().iter()
            .filter(|(s, st)| (st.groups.is_empty() || st.groups.iter().any(|g| &**g == group))
                && crate::agent::electorate::slot_names_group(s).is_none()
                && after.is_none_or(|a| &***s > a))
            .map(|(s, st)| (Arc::clone(s), st.clone()))
            .collect();
        slots.sort_by(|a, b| a.0.cmp(&b.0));
        let mut out = Vec::new();
        let mut bytes = 0usize;
        for (slot, st) in slots {
            if out.len() >= max_entries || bytes >= max_bytes { return (out, false); }
            let (accepted_ballot, held) = st.accepted.map_or((0, None), |(b, a)| (b, Some(a)));
            let accepted_digest = held.as_ref().map(Accepted::digest);
            let mut accepted_is_envelope = matches!(held, Some(Accepted::Envelope(_)));
            let mut accepted_value = held.as_ref().and_then(Accepted::value);
            if accepted_value.is_none()
                && let Some(d) = accepted_digest
                && let Some(env) = self.resolve_envelope_by_digest(&slot, &d) {
                    accepted_value = Some(env);
                    accepted_is_envelope = true;
                }
            if accepted_value.as_ref().is_some_and(|v| v.len() > MANIFEST_INLINE_CAP) { accepted_value = None; }
            bytes += accepted_value.as_ref().map_or(0, Bytes::len);
            out.push(ManifestEntry {
                tagged: !st.groups.is_empty(),
                slot, promised: st.promised, promised_to: st.promised_to, accepted_ballot, accepted_digest, accepted_value,
                accepted_is_envelope,
            });
        }
        (out, true)
    }

    /// The decision envelope whose bytes digest to `digest`, rebuilt from a decision record this node holds for
    /// `slot` (its value from the content-addressed key when the record stripped it). What resolves a manifest
    /// entry known only by digest — a predecessor member that restarted holding an acceptance over the acceptor
    /// record's value cap.
    pub(crate) fn resolve_envelope_by_digest(&self, slot: &str, digest: &[u8; 32]) -> Option<Bytes> {
        crate::consensus_life::records_with_values(&self.task_ctx.kv_state, slot).into_iter()
            .map(|(_, env)| env.encode())
            .find(|bytes| value_digest(bytes) == *digest)
    }

    /// **Pull one member's manifest** for retired `group`, page by page, as a member of `successor` (migration
    /// step 2): each page is asked for by the slot the last one ended at and matched on its nonce; `Err` when a page
    /// did not arrive within `timeout_ms`.
    pub(crate) async fn pull_manifest(
        &self, group: &str, successor: &str, member: &NodeId, timeout_ms: u64,
    ) -> Result<Vec<ManifestEntry>, String> {
        let me = &self.task_ctx.node_id;
        let mut page_rx = self.task_ctx.signal_handlers.register_with_capacity(Arc::from(consensus_kind::VOTE), 64);
        let mut after: Option<Arc<str>> = None;
        let mut all: Vec<ManifestEntry> = Vec::new();
        loop {
            let nonce = self.task_ctx.hlc.tick();
            let req = ConsensusMsg::CarryManifestRequest {
                group: Arc::from(group), successor: Arc::from(successor), proposer: me.clone(), after: after.clone(), nonce,
            };
            self.emit_async(
                Arc::from(consensus_kind::PROPOSE), SignalScope::Individual(member.clone()),
                self.sign_payload(encode_consensus_msg(&req)),
            ).await;
            let sleep = mycelium_core::sim_seam::sleep_ms("consensus.manifest", timeout_ms);
            tokio::pin!(sleep);
            loop {
                tokio::select! { biased;
                    _ = &mut sleep => return Err(format!("no manifest page from {member} for {group} within {timeout_ms} ms")),
                    Some(sig) = page_rx.recv() => {
                        match self.decode_verify(&sig) {
                            Some(ConsensusMsg::CarryManifestPage { group: g, successor: s, voter, after: a, nonce: n, entries, done })
                                if &*g == group && &*s == successor && voter == *member && a == after && n == nonce => {
                                    all.extend(entries);
                                    if done { return Ok(all); }
                                    after = all.last().map(|e| Arc::clone(&e.slot));
                                    break;
                                }
                            _ => continue,
                        }
                    }
                }
            }
        }
    }

    /// Whether a certificate for an electorate record verifies. A certificate is the decided **decision envelope**
    /// (row A: the value Paxos decided, whose `value` is the record) and the signed `VoteForValue`s for it: the
    /// envelope must be for `slot` and carry the record whose digest is `digest`, and the votes must be for the
    /// envelope's digest, at one ballot, from at least `need` of `electors` — every member a genesis names. Without
    /// `[tls]` nothing is signed, and the check is a shape.
    fn certificate_holds(&self, slot: &str, digest: &[u8; 32], raw: &Bytes, electors: &[NodeId], need: usize) -> bool {
        let Ok((envelope, votes)) = mycelium_core::serde_fixint::from_slice::<(Bytes, Vec<Bytes>)>(raw) else { return false };
        let Some(env) = crate::consensus_life::Envelope::decode(&envelope) else { return false };
        if *env.slot != *slot || env.value.as_ref().map(value_digest).as_ref() != Some(digest) { return false; }
        let want = value_digest(&envelope);
        let mut by_ballot: AHashMap<u64, AHashSet<NodeId>> = AHashMap::new();
        for v in &votes {
            if let Some(ConsensusMsg::VoteForValue { slot: s, ballot, voter, value_digest: d, .. }) = self.decode_verify_uncounted(v)
                && &*s == slot && d == want && electors.contains(&voter) {
                    by_ballot.entry(ballot).or_default().insert(voter);
                }
        }
        by_ballot.values().any(|v| v.len() >= need)
    }

    /// Test-only: this node's acceptor accepts `value` for `slot` at `ballot` on electorate `group`, exactly as
    /// its listener would on a `ProposeIn` — the claim gated (so the slot is tagged with the group), the record
    /// durable. Lets a test choose a value on a chosen set of acceptors without a proposer committing it.
    #[cfg(test)]
    pub(crate) async fn accept_for_test(&self, group: &str, slot: &Arc<str>, ballot: u64, value: &Bytes, proposer: &NodeId) -> bool {
        let Some(d) = self.electorate_view(group) else { return false };
        let gate = Gate { group: Arc::from(group), slot: Arc::clone(slot), epoch: d.epoch, kind: GateKind::Ordinary };
        let floor = self.floor(slot);
        // One envelope for one proposal, whichever acceptor accepts it: its token is the ballot, not this node's clock,
        // so two acceptors given the same (slot, ballot, value, proposer) hold the same bytes, as they would from one
        // proposer.
        let envelope = crate::consensus_life::Envelope::new(
            slot, value.clone(), crate::consensus_life::Term::Permanent, ballot, proposer.clone(), ballot,
        ).encode();
        let made_in = self.made_in(Some(&gate));
        self.claim_gated(Some(&gate), || claim_envelope_in(&self.task_ctx.consensus_accepted, slot, ballot, &envelope, proposer.id_hash(), floor, made_in))
            == Some(true) && self.persist_acceptor(slot).await
    }

    /// **The proposer's door for P2.** `Ok(Some(tag))` for a proposal on an electorate group (carrying
    /// its epoch, digest, vote filter and quorum), `Ok(None)` for one outside
    /// any, or a refusal by name. `carry` marks a carry ballot (migration step 3), admitted on a successor before
    /// its completion; an ordinary proposal on a successor waits for the completion.
    pub(crate) fn electorate_door(
        &self, scope: &SignalScope, slot: &Arc<str>, value: &Bytes, config: &ConsensusConfig, carry: Option<&str>,
    ) -> Result<Option<ElectorateTag>, DoorRefusal> {
        use crate::agent::electorate::{check_genesis, parse_carried_slot, parse_drop_slot, parse_genesis_slot, parse_retire_slot, valid_group};
        let me = &self.task_ctx.node_id;
        match scope {
            SignalScope::Group(group) => {
                self.check_slot_family(slot, group).map_err(|d| DoorRefusal::mismatch(Some(group), &d))?;
                let view = self.electorate_view(group);
                if let Some((_, epoch)) = parse_genesis_slot(slot).filter(|(g, _)| *g == &**group) {
                    if view.is_some() {
                        return Err(DoorRefusal::mismatch(Some(group), &format!(
                            "membership is fixed at genesis: {group} has an electorate, and a genesis decides nothing \
                             more — changing who decides is a migration to a successor group")));
                    }
                    let Some(next) = ElectorateDecl::decode(value).filter(|d| d.epoch == epoch) else {
                        return Err(DoorRefusal::mismatch(Some(group), "a genesis's value is not a genesis of its epoch"));
                    };
                    check_genesis(group, &next).map_err(|e| DoorRefusal::mismatch(Some(group), &e.to_string()))?;
                    if !next.contains(me) { return Err(DoorRefusal::NotAMember(Arc::clone(group))); }
                    if crate::agent::acceptor_guard::persistence_required(&self.task_ctx, &next) {
                        crate::agent::acceptor_guard::note_persistence_refused(&self.task_ctx, group, epoch, "door");
                        return Err(DoorRefusal::mismatch(Some(group), crate::agent::acceptor_guard::PERSISTENCE_REQUIRED_DETAIL));
                    }
                    // Successor first: each predecessor is an electorate visible here, not retired to another group.
                    for p in &next.predecessors {
                        if self.electorate_view(p).is_none() {
                            return Err(DoorRefusal::mismatch(Some(group), &format!("predecessor {p} has no electorate visible here")));
                        }
                        if let Some(r) = self.retirement_view(p) && r.successor != **group {
                            return Err(DoorRefusal::mismatch(Some(group), &format!("predecessor {p} is already retired to {}", r.successor)));
                        }
                    }
                    if next.exclusive_default {
                        match crate::agent::electorate::live_default(&self.task_ctx) {
                            Ok(None) => {}
                            Ok(Some(g)) => return Err(DoorRefusal::mismatch(Some(group), &format!(
                                "{g} already holds the fleet's exclusive default; the default moves only by retirement"))),
                            Err(e) => return Err(DoorRefusal::mismatch(Some(group), &e)),
                        }
                    }
                    return Ok(Some(ElectorateTag {
                        epoch: 0, digest: [0; 32], quorum: next.members.len(),
                        voters: next.members.iter().map(NodeId::id_hash).collect(),
                        gate: Gate { group: Arc::clone(group), slot: Arc::clone(slot), epoch: 0, kind: GateKind::Genesis(epoch) },
                        carry: None,
                    }));
                }
                if parse_retire_slot(slot).is_some_and(|g| g == &**group) {
                    let Some(d) = view else { return Err(DoorRefusal::mismatch(Some(group), "no electorate to retire")) };
                    if !d.contains(me) { return Err(DoorRefusal::NotAMember(Arc::clone(group))); }
                    if let Some(r) = self.retirement_view(group) {
                        return Err(DoorRefusal::mismatch(Some(group), &format!("{group} is already retired to {}", r.successor)));
                    }
                    let Some(r) = Retirement::decode(value).filter(|r| r.group == **group && r.epoch == d.epoch
                        && valid_group(&r.successor) && r.successor != **group) else {
                        return Err(DoorRefusal::mismatch(Some(group), "a retirement's value does not retire this electorate"));
                    };
                    // Successor first: the successor is declared, naming this group, before it retires; a group retires
                    // only once every predecessor is complete or dropped; the default is passed exactly when held.
                    if let Err(why) = self.successor_names(&r) { return Err(DoorRefusal::mismatch(Some(group), &why)); }
                    if let Err(why) = self.retirable(&d) { return Err(DoorRefusal::mismatch(Some(group), &why)); }
                    if let Err(why) = self.default_passes(&d, r.passes_default) { return Err(DoorRefusal::mismatch(Some(group), &why)); }
                    // No roster check: the roster moving away from a frozen electorate is what a retirement is for.
                    return Ok(Some(ElectorateTag::of(&d, GateKind::Retire, slot)));
                }
                if let Some((_, p)) = parse_carried_slot(slot).filter(|(g, _)| *g == &**group) {
                    let Some(d) = view else { return Err(DoorRefusal::mismatch(Some(group), "no electorate to complete")) };
                    if !d.contains(me) { return Err(DoorRefusal::NotAMember(Arc::clone(group))); }
                    if self.closed(group) { return Err(DoorRefusal::mismatch(Some(group), &self.closed_detail(group))); }
                    let c = Completion::decode(value);
                    if let Err(why) = self.completion_acceptable(&d, p, c.as_ref()) { return Err(DoorRefusal::mismatch(Some(group), &why)); }
                    if c.is_none() { return Err(DoorRefusal::mismatch(Some(group), "a completion's value does not decode as one")); }
                    return Ok(Some(ElectorateTag::of(&d, GateKind::Ordinary, slot)));
                }
                if let Some((_, p)) = parse_drop_slot(slot).filter(|(g, _)| *g == &**group) {
                    let Some(d) = view else { return Err(DoorRefusal::mismatch(Some(group), "no electorate to drop from")) };
                    if !d.contains(me) { return Err(DoorRefusal::NotAMember(Arc::clone(group))); }
                    if self.closed(group) { return Err(DoorRefusal::mismatch(Some(group), &self.closed_detail(group))); }
                    let dr = PredecessorDrop::decode(value);
                    if let Err(why) = self.drop_acceptable(&d, p, dr.as_ref()) { return Err(DoorRefusal::mismatch(Some(group), &why)); }
                    if dr.is_none() { return Err(DoorRefusal::mismatch(Some(group), "a drop's value does not decode as one")); }
                    return Ok(Some(ElectorateTag::of(&d, GateKind::Ordinary, slot)));
                }
                match view {
                    Some(d) => {
                        if !d.contains(me) { return Err(DoorRefusal::NotAMember(Arc::clone(group))); }
                        if self.closed(group) { return Err(DoorRefusal::mismatch(Some(group), &self.closed_detail(group))); }
                        let roster = crate::agent::electorate::sorted_members(
                            crate::agent::helpers::group_members_ctx(&self.task_ctx, group));
                        if roster != d.members {
                            note_roster_mismatch(slot, group, d.epoch);
                            return Err(DoorRefusal::mismatch(Some(group),
                                "the group roster differs from its electorate — membership is fixed at genesis; a member \
                                 joined or left the group (changing who decides is a migration)"));
                        }
                        // A carry ballot from predecessor `p` runs once `p`'s retirement to this group is visible;
                        // anything else waits until every predecessor has retired and every carry is complete
                        // (migration steps 1, 3 and 4).
                        match carry {
                            Some(p) => self.carry_admissible(&d, p, slot).map_err(|why| DoorRefusal::mismatch(Some(group), &why))?,
                            None => self.migration_complete(&d).map_err(|why| DoorRefusal::mismatch(Some(group), &why))?,
                        }
                        let mut tag = ElectorateTag::of(&d, GateKind::Ordinary, slot);
                        tag.carry = carry.map(Arc::from);
                        Ok(Some(tag))
                    }
                    None => match self.refuse_ungoverned(config, slot, Some(group)) {
                        Some(_) => Err(DoorRefusal::NotGoverned(Some(Arc::clone(group)))),
                        None => Ok(None),
                    },
                }
            }
            SignalScope::Groups(groups) => {
                // A slot that names a group — `leader/{g}`, any `electorate/{g}/…` — is decided only under exactly
                // `Group(g)`, whatever the default state or `consensus_require_electorate` (#601 final review, D1).
                if let Some(g) = crate::agent::electorate::slot_names_group(slot) {
                    return Err(DoorRefusal::mismatch(Some(&Arc::from(g)), &format!(
                        "slot {slot} is decided only in group {g}'s own scope, never by a cross-group proposal")));
                }
                if let Some(g) = groups.iter().find(|g| self.electorate_view(g).is_some()) {
                    return Err(DoorRefusal::mismatch(Some(g),
                        "an electorate group decides only through its own electorate, never inside a cross-group proposal"));
                }
                // An exclusive slot's home is never a cross-group proposal (round 3, finding 3).
                if let Some(why) = self.cross_group_slot_refusal(slot, groups) {
                    return Err(DoorRefusal::mismatch(groups.first(), &why));
                }
                match self.refuse_ungoverned(config, slot, groups.first()) {
                    Some(_) => Err(DoorRefusal::NotGoverned(groups.first().cloned())),
                    None => Ok(None),
                }
            }
            _ => {
                // D1: a slot that names a group is never decided across the cluster — its votes would be signed at
                // cluster scope and assemble a certificate the group's gate never saw.
                if let Some(g) = crate::agent::electorate::slot_names_group(slot) {
                    return Err(DoorRefusal::mismatch(Some(&Arc::from(g)), &format!(
                        "slot {slot} is decided only in group {g}'s own scope, never across the cluster")));
                }
                if crate::agent::electorate::is_safety_sensitive(config, slot) {
                    match crate::agent::electorate::exclusive_electorate(&self.task_ctx) {
                        Ok(Some(g)) => return Err(DoorRefusal::Mismatch {
                            group: Some(Arc::from(g.as_str())),
                            detail: Arc::from(format!("the fleet decides exclusive outcomes in electorate group {g}, \
                                                       not across the whole cluster").as_str()),
                        }),
                        Err(detail) => return Err(DoorRefusal::Mismatch { group: None, detail: Arc::from(detail.as_str()) }),
                        Ok(None) => {}
                    }
                }
                match self.refuse_ungoverned(config, slot, None) {
                    Some(_) => Err(DoorRefusal::NotGoverned(None)),
                    None => Ok(None),
                }
            }
        }
    }

    /// Why a cross-group proposal may not decide `slot`: a slot that names its group, or a fleet-exclusive slot
    /// while the fleet decides those in an electorate (or the setting disagrees). `None` when it may.
    fn cross_group_slot_refusal(&self, slot: &str, groups: &[Arc<str>]) -> Option<String> {
        use crate::agent::electorate::{exclusive_electorate, is_fleet_exclusive_slot, slot_names_group};
        if let Some(named) = slot_names_group(slot) && !groups.iter().all(|g| &**g == named) {
            return Some(format!("slot {slot} belongs to group {named}"));
        }
        if is_fleet_exclusive_slot(slot) {
            return match exclusive_electorate(&self.task_ctx) {
                Ok(None) => None,
                Ok(Some(g)) => Some(format!("slot {slot} is decided in the fleet's electorate {g}, never by a cross-group proposal")),
                Err(e) => Some(e),
            };
        }
        None
    }

    /// **Which group may decide a slot** (round 2, finding 2c): a fleet-exclusive slot (`lock/`, `consistent/`,
    /// a commitment award) only in the fleet's exclusive electorate, and a slot that names its
    /// group (`leader/{g}`, `electorate/{g}/…`) only in that group — so two groups never decide one
    /// `consensus/committed/{slot}`. `Err` says why not.
    pub(crate) fn check_slot_family(&self, slot: &str, group: &str) -> Result<(), String> {
        use crate::agent::electorate::{exclusive_electorate, is_fleet_exclusive_slot, slot_names_group};
        if let Some(named) = slot_names_group(slot) && named != group {
            return Err(format!("slot {slot} belongs to group {named}, not {group}"));
        }
        if is_fleet_exclusive_slot(slot) {
            return match exclusive_electorate(&self.task_ctx) {
                Ok(Some(g)) if g == group => Ok(()),
                Ok(Some(g)) => Err(format!("slot {slot} is decided in the fleet's electorate {g}, not {group}")),
                Ok(None) => Err(format!("slot {slot} is decided across the cluster (no electorate is the fleet's \
                                         exclusive default), never in group {group}")),
                Err(e) => Err(e),
            };
        }
        Ok(())
    }

    /// **The acceptor's door for P2**: may this node answer a proposal for `slot` arriving under `scope`
    /// that names electorate `(epoch, digest)` — `None` for a legacy message, which names none? `Ok(gate)` to
    /// answer, the claim then made through that gate; `Err((epoch, digest))` — this node's own electorate (the
    /// one it adopted) — to refuse with `StaleElectorate`.
    ///
    /// `proposed` is the proposal's value as it arrived — a decision envelope (`true`, row A) or a legacy value —
    /// and `None` for a prepare.
    ///
    /// `carry` names the predecessor a `CarryPrepare` / `CarryPropose` carries from (migration step 3): admitted
    /// once that predecessor's retirement to this group is visible here; an ordinary proposal on a successor is
    /// admitted only once every predecessor has retired and every carry is complete (steps 1 and 4) — fail closed
    /// at the acceptor as at the door.
    pub(crate) fn electorate_admits(
        &self, scope: &SignalScope, slot: &str, named: Option<(u64, [u8; 32])>, proposer: &NodeId, proposed: Option<(&Bytes, bool)>,
        carry: Option<&str>,
    ) -> Result<Option<Gate>, (u64, [u8; 32])> {
        let raw = proposed.map(|(b, env)| if env { raw_of(b) } else { Some(b.clone()) });
        use crate::agent::electorate::{is_fleet_exclusive_slot, parse_carried_slot, parse_drop_slot, parse_genesis_slot, parse_retire_slot, valid_group};
        let me = &self.task_ctx.node_id;
        let group = match scope {
            SignalScope::Group(g) => Arc::clone(g),
            // Outside exactly `Group(g)` (#601 final review): a tagged message is never answered — the scope is not
            // inside the signed payload, and only a group's scope runs the gate (D2) — nor is a slot that names a
            // group, whatever the default state or `consensus_require_electorate` (D1): cluster-signed votes would
            // otherwise assemble a certificate for `electorate/{g}/…` that the group's gate never saw.
            _ if named.is_some() || crate::agent::electorate::slot_names_group(slot).is_some() => {
                return Err(crate::agent::electorate::slot_names_group(slot)
                    .and_then(|g| self.electorate_view(g))
                    .map_or((0, [0; 32]), |d| (d.epoch, d.digest())));
            }
            SignalScope::Groups(gs) => {
                // A cross-group proposal over an electorate group this node holds is not answered, nor one for an
                // exclusive slot whose home is the fleet's electorate (round 3, finding 3).
                if let Some(d) = gs.iter().find_map(|g| self.electorate_view(g)) {
                    return Err((d.epoch, d.digest()));
                }
                return match self.cross_group_slot_refusal(slot, gs) {
                    Some(_) => Err((0, [0; 32])),
                    None => Ok(None),
                };
            }
            _ => {
                // A cluster-scoped proposal for an exclusive slot — every family, commitment
                // awards included (round 2, finding 2b) — while the fleet decides those in an electorate group,
                // is not answered: a lagging or pre-P2 proposer cannot decide one across the cluster.
                let exclusive = crate::agent::electorate::SAFETY_SLOT_FAMILIES.iter().any(|f| slot.starts_with(f))
                    || is_fleet_exclusive_slot(slot);
                // While the fleet's exclusive electorate cannot be named here — two groups marked the default, or a
                // `consensus_electorate` that disagrees — such a slot has no home, and is refused too (fail closed), a
                // tagged message as much as an untagged one (round 5, D5).
                if exclusive {
                    match crate::agent::electorate::exclusive_electorate(&self.task_ctx) {
                        Ok(Some(g)) => if let Some(d) = self.electorate_view(&g) { return Err((d.epoch, d.digest())); },
                        Err(_) => return Err((0, [0; 32])),
                        Ok(None) => {}
                    }
                }
                return Ok(None);
            }
        };
        let view = self.electorate_view(&group);
        let own = view.as_ref().map_or((0, [0; 32]), |d| (d.epoch, d.digest()));
        if self.check_slot_family(slot, &group).is_err() { return Err(own); }
        if let Some((_, epoch)) = parse_genesis_slot(slot).filter(|(g, _)| *g == &*group) {
            // A genesis attempt: answered by the members it names, none of which holds an electorate for the group.
            if view.is_some() || named != Some((0, [0; 32])) { return Err(own); }
            // A genesis is answered only by the members it names; one with no `[persistence]` does not answer
            // (`acceptor_guard`, detection 1), so a genesis naming it is never decided.
            if self.task_ctx.config.persistence.is_none() {
                crate::agent::acceptor_guard::note_persistence_refused(&self.task_ctx, &group, epoch, "acceptor");
                return Err((0, [0; 32]));
            }
            let gate = Gate { group: Arc::clone(&group), slot: Arc::from(slot), epoch: 0, kind: GateKind::Genesis(epoch) };
            return match (raw, proposed) {
                (None, _) => Ok(Some(gate)), // a prepare carries no value
                (Some(Some(v)), Some((as_proposed, _))) if self.genesis_acceptable(&group, epoch, &v, as_proposed, proposer) => Ok(Some(gate)),
                _ => Err((0, [0; 32])),
            };
        }
        let retiring = parse_retire_slot(slot).is_some_and(|g| g == &*group);
        let carried = parse_carried_slot(slot).filter(|(g, _)| *g == &*group).map(|(_, p)| p.to_string());
        let dropping = parse_drop_slot(slot).filter(|(g, _)| *g == &*group).map(|(_, p)| p.to_string());
        match (view, named) {
            // Not an electorate group here, and a legacy message: nothing changes — unless this node touched one of
            // the group's genesis attempts. Then it is an electorate in formation, and an untagged proposal is refused
            // until the genesis is adopted (round 3, finding 4). A retirement or a completion is never a legacy slot.
            (None, None) => if retiring || carried.is_some() || dropping.is_some() || self.forming(&group) { Err((0, [0; 32])) } else { Ok(None) },
            (None, Some(_)) | (Some(_), None) => Err(own),
            (Some(d), Some((epoch, digest))) => {
                if epoch != d.epoch || digest != own.1 || !d.contains(me) || !d.contains(proposer) {
                    return Err(own);
                }
                let gate = |kind| Some(Gate { group: Arc::clone(&group), slot: Arc::from(slot), epoch: d.epoch, kind });
                if retiring {
                    // The retirement's value must retire this electorate to a successor already declared, naming this
                    // group among its predecessors, once every predecessor of this group is complete or dropped as
                    // seen here, passing the default exactly when held (successor first; migration step 1). **The
                    // prepare is checked the same way before it closes the group** (review of #606, finding 1): it
                    // carries no value, so it requires some live successor naming this group rather than the one
                    // named; a prepare that fails the checks is refused without closing anything. A group closed by
                    // a retirement that never completes is completed by `retire_electorate` from any member.
                    return match raw.map(|v| v.and_then(|v| Retirement::decode(&v))) {
                        None => {
                            let checks = self.retirable(&d).and_then(|()| if self.has_live_successor_naming(&group) { Ok(()) } else {
                                Err(format!("no live successor naming {group} is visible here — it is declared first"))
                            });
                            match checks {
                                Ok(()) => Ok(gate(GateKind::Retire)),
                                Err(why) => { note_waiting(slot, &why); Err(own) }
                            }
                        }
                        Some(Some(r)) if r.group == *group && r.epoch == d.epoch && valid_group(&r.successor)
                            && r.successor != *group => {
                                let checks = self.successor_names(&r)
                                    .and_then(|()| self.retirable(&d))
                                    .and_then(|()| self.default_passes(&d, r.passes_default));
                                match checks {
                                    Ok(()) => Ok(gate(GateKind::Retire)),
                                    Err(why) => { note_waiting(slot, &why); Err(own) }
                                }
                            },
                        Some(_) => Err(own),
                    };
                }
                if let Some(p) = dropping {
                    if self.closed(&group) { return Err((d.epoch + 1, own.1)); }
                    let dr = match raw {
                        None => None,
                        Some(Some(v)) => match PredecessorDrop::decode(&v) { Some(dr) => Some(dr), None => return Err(own) },
                        Some(None) => return Err(own),
                    };
                    return match self.drop_acceptable(&d, &p, dr.as_ref()) {
                        Ok(()) => Ok(gate(GateKind::Ordinary)),
                        Err(why) => { note_waiting(slot, &why); Err(own) }
                    };
                }
                if let Some(p) = carried {
                    if self.closed(&group) { return Err((d.epoch + 1, own.1)); }
                    let c = match raw {
                        None => None,
                        Some(Some(v)) => match Completion::decode(&v) { Some(c) => Some(c), None => return Err(own) },
                        Some(None) => return Err(own),
                    };
                    return match self.completion_acceptable(&d, &p, c.as_ref()) {
                        Ok(()) => Ok(gate(GateKind::Ordinary)),
                        Err(why) => { note_waiting(slot, &why); Err(own) }
                    };
                }
                if self.closed(&group) { return Err((d.epoch + 1, own.1)); }
                // A carry ballot from `p` is answered once `p`'s retirement to this group is visible here; anything
                // else once every predecessor has retired and every carry is complete (migration steps 1, 3, 4).
                let admissible = match carry {
                    Some(p) => self.carry_admissible(&d, p, slot),
                    None => self.migration_complete(&d),
                };
                if let Err(why) = admissible { note_waiting(slot, &why); return Err((d.epoch + 1, own.1)); }
                Ok(gate(GateKind::Ordinary))
            }
        }
    }

    /// Whether this node's acceptor may accept `value` as genesis attempt `epoch` of `group` from `proposer`
    /// (rounds 4–5): a well-formed genesis of that epoch naming both; the roster this node sees is its member set; it
    /// declares the default only while no group holds it; a genesis it supersedes is the one this node accepted, when
    /// this node is among its members; and this node has accepted no other value for the attempt.
    fn genesis_acceptable(&self, group: &str, epoch: u64, value: &Bytes, as_proposed: &Bytes, proposer: &NodeId) -> bool {
        use crate::agent::electorate::{check_genesis, genesis_slot, sorted_members};
        let me = &self.task_ctx.node_id;
        let Some(next) = ElectorateDecl::decode(value).filter(|d| d.epoch == epoch) else { return false };
        if check_genesis(group, &next).is_err() || !next.contains(me) || !next.contains(proposer) { return false; }
        if sorted_members(crate::agent::helpers::group_members_ctx(&self.task_ctx, group)) != next.members { return false; }
        // Successor first: each predecessor is an electorate here, not retired to another group.
        if next.predecessors.iter().any(|p| self.electorate_view(p).is_none()
            || self.retirement_view(p).is_some_and(|r| r.successor != group)) {
            return false;
        }
        // One default: a genesis may declare it only while no group holds it (round 5).
        if next.exclusive_default && !matches!(crate::agent::electorate::live_default(&self.task_ctx), Ok(None)) { return false; }
        let held = |e: u64| self.task_ctx.consensus_accepted.pin().get(genesis_slot(group, e).as_str())
            .and_then(|s| s.accepted.as_ref().map(|(_, a)| a.clone()));
        // A member the superseded genesis names must hold exactly it: its record (by digest), or — after a restart,
        // when only the digest of what it accepted survives — the very envelope the declaring member holds.
        if let Some(s) = &next.supersedes && s.members.contains(me) {
            let holds = match held(s.epoch) {
                Some(Accepted::DigestOnly(d)) => d == s.envelope,
                Some(a) => raw_accepted(&a).is_some_and(|r| value_digest(&r) == s.digest),
                None => false,
            };
            if !holds { return false; }
        }
        // One value per attempt: the same record (in any envelope), or after a restart the same envelope.
        match held(epoch) {
            None => true,
            Some(Accepted::DigestOnly(d)) => d == value_digest(as_proposed),
            Some(a) => raw_accepted(&a).is_some_and(|r| r == *value),
        }
    }

    /// A safety-sensitive proposal to a scope that is not an electorate group: refused
    /// [`ConsensusResult::ElectorateNotGoverned`] when the node requires an electorate
    /// (`consensus_require_electorate`), otherwise counted and let through as before. `None` for a
    /// proposal that is not safety-sensitive.
    fn refuse_ungoverned(&self, config: &ConsensusConfig, slot: &Arc<str>, group: Option<&Arc<str>>) -> Option<ConsensusResult> {
        if !crate::agent::electorate::is_safety_sensitive(config, slot) {
            return None;
        }
        if self.task_ctx.config.consensus_require_electorate {
            tracing::warn!(slot = %slot, group = ?group.map(|g| &**g),
                "consensus: refusing a safety-sensitive proposal outside an electorate group");
            return Some(ConsensusResult::ElectorateNotGoverned { slot: Arc::clone(slot), group: group.cloned() });
        }
        #[cfg(feature = "metrics")]
        metrics::counter!("mycelium_consensus_ungoverned_safety_total").increment(1);
        None
    }

    /// Proposes `value` for `slot` requiring independent quorum from each group in `groups`.
    ///
    /// Commits only when every group reaches its configured [`GroupQuorum::quorum`] fraction.
    /// Uses a single ballot round so the commit is atomic — no group can commit without
    /// all others also committing.
    ///
    /// Called by [`crate::ConsensusHandle::cross_group_propose`].
    pub(crate) async fn cross_propose(
        &self,
        slot:   Arc<str>,
        value:  Bytes,
        groups: &[GroupQuorum],
        config: ConsensusConfig,
    ) -> Proposed {
        let asked = value.clone();
        let (mut end, last_wait) = (Ending::of(&config), config.phase1_timeout);
        let proposed = own_or_superseded(self.cross_propose_inner(slot, value, groups, config, &mut end).await, &asked);
        self.settle(proposed, &end, last_wait).await
    }

    async fn cross_propose_inner(
        &self,
        slot:   Arc<str>,
        value:  Bytes,
        groups: &[GroupQuorum],
        config: ConsensusConfig,
        end:    &mut Ending,
    ) -> Proposed {
        if groups.is_empty() {
            #[cfg(feature = "metrics")]
            metrics::counter!("mycelium_consensus_timeouts_total", "reason" => "empty_groups")
                .increment(1);
            return Err(ConsensusResult::Timeout {
                slot,
                ballots_tried: 0, votes_last_ballot: 0, quorum_required: 0,
            });
        }

        // P2, as at `propose_inner`'s door: an electorate group decides only through its own electorate, so a
        // cross-group proposal naming one is refused by name; a safety-sensitive cross-group proposal is not an
        // electorate, and is refused when the node requires one.
        let scope_groups = SignalScope::Groups(groups.iter().map(|g| Arc::from(g.group.as_str())).collect());
        if let Err(refused) = self.electorate_door(&scope_groups, &slot, &value, &config, None) {
            return Err(refused.into_result(slot));
        }

        // Per-group state (rebuilt from KV once before the ballot loop).
        let mut group_states: AHashMap<Arc<str>, CrossState> = AHashMap::new();
        for gq in groups {
            let prefix  = grp_prefix(&gq.group);
            let entries = scan_kv_prefix(&self.task_ctx.kv_state, &prefix);
            let members: ahash::AHashSet<NodeId> = entries.iter()
                .filter_map(|(key, _)| key.strip_prefix(&prefix).and_then(|s| s.parse().ok()))
                .collect();
            group_states.insert(Arc::from(gq.group.as_str()), CrossState {
                members,
                quorum_frac: gq.quorum.clamp(0.001, 1.0),
                accepts: 0,
                seen: ahash::AHashSet::new(),
            });
        }
        // ER36 (R11-08): what a timeout reports as required is the sum of each group's quorum — the figure its
        // `votes_last_ballot` (the sum of each group's accepts) is compared with — not the number of groups.
        let quorum_required: usize = group_states.values()
            .map(|gs| cross_group_quorum(gs.members.len(), gs.quorum_frac))
            .sum();

        if crate::agent::acceptor_guard::withheld(&self.task_ctx, &slot) {
            return Err(crate::agent::acceptor_guard::withheld_timeout(&self.task_ctx, slot, 0, quorum_required));
        }

        let ballot_key = format!("{}{}", consensus_ns::BALLOT,    &*slot);
        let commit_key = format!("{}{}", consensus_ns::COMMITTED, &*slot);

        // The value this proposer carries; replaced by any higher-balloted accepted value an
        // acceptor reports. `adopted_from` is the ballot it was accepted at (0 = ours).
        let mut value = value;
        let mut adopted_from: u64 = 0;

        // Epoch lease window (ms), with the same renewal exception as `propose`:
        // a live same-value leased commitment may be re-proposed to refresh it.
        let lease_ms = config.committed_lease_secs.map(|s| s.saturating_mul(1000));
        let superseded_by_live = |existing: &[u8; 32], current: &Bytes| -> bool {
            !(lease_ms.is_some() && raw_of(current).map(|r| value_digest(&r)).as_ref() == Some(existing))
        };

        if let Some(existing) = self.live_digest(&slot)
            && !(lease_ms.is_some() && existing == value_digest(&value)) {
                let ballot = self.read_ballot(&ballot_key);
                return Err(live_decision_refusal(slot, &existing, &value_digest(&value), ballot));
            }

        // Pre-compute voter → group membership for O(1) lookup during vote collection.
        let mut node_groups: AHashMap<NodeId, Vec<Arc<str>>> = AHashMap::new();
        for (gname, gs) in &group_states {
            for nid in &gs.members {
                node_groups.entry(nid.clone()).or_default().push(Arc::clone(gname));
            }
        }

        let scope = SignalScope::Groups(
            groups.iter().map(|g| Arc::from(g.group.as_str())).collect(),
        );

        let mut vote_rx = self.task_ctx.signal_handlers.register_with_capacity(
            Arc::from(consensus_kind::VOTE), 512,
        );
        let mut nack_rx = self.task_ctx.signal_handlers.register_with_capacity(
            Arc::from(consensus_kind::NACK), 64,
        );

        let Some(mut ballot) = next_ballot(self.read_ballot(&ballot_key).max(self.floor(&slot))) else {
            return Err(self.ballots_exhausted(slot, 0, quorum_required));
        };
        // Row A: the decision envelope (design §2.1), as in `propose`.
        let carry = self.build_carry(&slot, &value, lease_ms, ballot);
        value = carry.own.encode();
        end.proposes(self, &slot, &carry.own, lease_ms.is_some(), quorum_required);
        let own_bytes = value.clone();
        let mut last = LastAttempt::None;

        let mut rivals = Rivals::listen(&self.task_ctx);
        for _attempt in 0..config.max_ballots {
            end.ballots = _attempt + 1;
            if crate::agent::acceptor_guard::withheld(&self.task_ctx, &slot) {
                return Err(crate::agent::acceptor_guard::withheld_timeout(&self.task_ctx, slot, _attempt, quorum_required));
            }
            for gs in group_states.values_mut() { gs.begin_attempt(); }

            // Phase 1, with the same per-group quorum the commit needs — see `propose`.
            let ready = |p: &AHashSet<NodeId>| group_states.values().all(|gs| {
                gs.members.iter().filter(|m| p.contains(*m)).count()
                    >= cross_group_quorum(gs.members.len(), gs.quorum_frac)
            });
            let bound_ms = self.asks_clocks(&slot, value == own_bytes, end, None);
            let phase1 = self.prepare_phase(
                &mut vote_rx, &mut nack_rx, &scope, &slot, ballot, &value, &ready, None, None,
                config.phase1_timeout, &carry, bound_ms,
            ).await;
            let retry_floor = match phase1 {
                Phase1::Ready(Phase1Choice::Keep) => {
                    if let Some(Err(detail)) = bound_ms.map(|ms| self.clock_still_fits(&carry.own, &end.began, ms)) {
                        return Err(clock_apart(slot, detail));
                    }
                    None
                }
                Phase1::ClockApart(detail) => return Err(clock_apart(slot, detail)),
                Phase1::Ready(Phase1Choice::Adopt(ab, v)) => {
                    adopted_from = ab;
                    value = v;
                    None
                }
                Phase1::DecidedOtherwise(told) => {
                    note_told(&self.task_ctx, &carry.own, told);
                    return Err(ConsensusResult::Superseded { slot, ballot: self.read_ballot(&ballot_key) });
                }
                Phase1::Ready(Phase1Choice::Blocked) => {
                    last = LastAttempt::Blocked;
                    Some(0)
                }
                Phase1::Short(others) => {
                    last = LastAttempt::Prepare { others };
                    Some(0)
                }
                Phase1::Refused(seen) => {
                    last = LastAttempt::Contended;
                    Some(seen)
                }
                Phase1::Unrecorded => return Err(self.unrecorded(slot, _attempt + 1, quorum_required)),
                // Unreachable: a cross-group proposal carries no electorate. Refused all the same.
                Phase1::Stale(seen) => return Err(stale_result(slot, &scope, None, seen)),
                Phase1::Closed => return Err(gate_refused(slot, None)),
            };
            if let Some(floor) = retry_floor {
                if last == LastAttempt::Contended && _attempt + 1 < config.max_ballots { self.stand_back(&slot, (ballot, floor), &mut rivals, end).await; }
                if _attempt + 1 < config.max_ballots { ballot_retry_pause(config.ballot_retry_jitter_ms).await; }
                let Some(next) = next_ballot(floor.max(self.read_ballot(&ballot_key)).max(ballot)) else {
                    return Err(self.ballots_exhausted(slot, _attempt + 1, quorum_required));
                };
                ballot = next;
                continue;
            }
            last = LastAttempt::Vote;

            // A fresh refusal channel for phase 2 — see `propose`.
            nack_rx = self.task_ctx.signal_handlers.register_with_capacity(
                Arc::from(consensus_kind::NACK), 64,
            );

            // The node-level gate `propose` passes too: one value per ballot from this node, however
            // many proposals it runs for the slot at once. This proposer does not count its own vote
            // here; the claim is the gate, not a vote.
            let floor = self.floor(&slot);
            if !claim_envelope_in(&self.task_ctx.consensus_accepted, &slot, ballot, &value, self.task_ctx.node_id.id_hash(), floor, self.made_in(None)) {
                last = LastAttempt::Contended;
                if _attempt + 1 < config.max_ballots { self.stand_back(&slot, (ballot, ballot), &mut rivals, end).await; }
                let Some(next) = next_ballot(ballot.max(self.read_ballot(&ballot_key))) else {
                    return Err(self.ballots_exhausted(slot, _attempt + 1, quorum_required));
                };
                ballot = next;
                continue;
            }
            end.claimed |= value == own_bytes;
            if !self.persist_acceptor(&slot).await {
                return Err(self.unrecorded(slot, _attempt + 1, quorum_required));
            }
            self.raise_ballot(&ballot_key, ballot).await;

            let propose_msg = ConsensusMsg::ProposeTerm {
                slot: Arc::clone(&slot), ballot, envelope: value.clone(),
                proposer: self.task_ctx.node_id.clone(),
            };
            self.emit_async(
                Arc::from(consensus_kind::PROPOSE),
                scope.clone(),
                self.sign_payload(encode_consensus_msg(&propose_msg)),
            ).await;

            let deadline  = time::Instant::now() + config.phase1_timeout;
            let sleep_fut = time::sleep_until(deadline);
            tokio::pin!(sleep_fut);
            let mut nack_ballot = 0u64;
            // The highest `(accepted_ballot, value)` any acceptor reported this attempt. A
            // proposer that learns of an accepted value must adopt it rather than retry its own.
            let mut learned: Option<(u64, Bytes, bool)> = None;

            'collect: loop {
                tokio::select! { biased;
                    _ = &mut sleep_fut => break 'collect,
                    Some(sig) = vote_rx.recv() => {
                        // **Only a vote bound to this value counts.** One counted for its
                        // (slot, ballot) alone could be a vote cast for a *different* value at the same
                        // ballot — which two concurrent proposers reach by construction, because
                        // ballots come from a shared key. See `ConsensusMsg::VoteForValue`.
                        let want = value_digest(&value);
                        let (s, b, voter) = match self.decode_verify(&sig) {
                            Some(ConsensusMsg::VoteForValue {
                                slot: s, ballot: b, voter, value_digest: d, asked_by, ..
                            }) if d == want && asked_by == self.task_ctx.names.mine() => (s, b, voter),
                            _ => continue 'collect,
                        };
                        if s != slot || b != ballot { continue 'collect; }

                        if let Some(gnames) = node_groups.get(&voter) {
                            for gname in gnames {
                                if let Some(gs) = group_states.get_mut(gname) {
                                    // Count each DISTINCT voter once — a re-delivered vote
                                    // (gossip re-flood / duplicate PROPOSE) must not inflate
                                    // the tally (the sibling `propose` path is NodeId-keyed too).
                                    gs.count(&voter);
                                }
                            }
                        }

                        // Commit when every group has independently reached its fraction.
                        let all_ready = group_states.values().all(|gs| {
                            gs.accepts >= cross_group_quorum(gs.members.len(), gs.quorum_frac)
                        });
                        if all_ready {
                            // Lost race with another proposer mid-ballot: refuse
                            // to clobber a different live commitment.
                            if let Some(existing) = self.live_digest(&slot)
                                && raw_of(&value).map(|r| value_digest(&r)) != Some(existing) {
                                    return Err(ConsensusResult::Superseded {
                                        slot, ballot: self.read_ballot(&ballot_key),
                                    });
                                }
                            return Ok(self.commit_decision(&scope, &slot, ballot, &value, &commit_key, lease_ms, Synced::Yes).await);
                        }
                    }
                    Some(sig) = nack_rx.recv() => {
                        match self.decode_verify(&sig) {
                            Some(ConsensusMsg::PromiseTerm {
                                slot: s, seen_ballot, accepted_ballot, accepted, accepted_is_envelope,
                            }) if s == slot && seen_ballot >= ballot => {
                                nack_ballot = seen_ballot;
                                last = LastAttempt::Contended;
                                if let Some(v) = accepted
                                    && accepted_ballot >= learned.as_ref().map(|(b, _, _)| *b).unwrap_or(0) {
                                        learned = Some((accepted_ballot, v, accepted_is_envelope));
                                    }
                                break 'collect;
                            }
                            Some(ConsensusMsg::Nack { slot: s, seen_ballot })
                                if s == slot && seen_ballot >= ballot => {
                                nack_ballot = seen_ballot;
                                last = LastAttempt::Contended;
                                break 'collect;
                            }
                            _ => {}
                        }
                    }
                }
            }

            if let Some(existing) = self.live_digest(&slot)
                && superseded_by_live(&existing, &value) {
                    let ballot = self.read_ballot(&ballot_key);
                    return Err(live_decision_refusal(slot, &existing, &carry.own.value_digest, ballot));
                }

            if nack_ballot > 0 && _attempt + 1 < config.max_ballots { self.stand_back(&slot, (ballot, nack_ballot), &mut rivals, end).await; }
            if _attempt + 1 < config.max_ballots { ballot_retry_pause(config.ballot_retry_jitter_ms).await; }
            // Adopt before retrying: a value an acceptor already holds outranks ours.
            if let Some((ab, v, is_env)) = learned.take()
                && ab >= adopted_from
                && let (_, _, Some(env)) = carry.report(&slot, ab, None, Some(v), is_env)
                && !carry.renews(&env) {
                    adopted_from = ab;
                    value = env;
                }
            let Some(next) = next_ballot(nack_ballot.max(self.read_ballot(&ballot_key)).max(ballot)) else {
                return Err(self.ballots_exhausted(slot, _attempt + 1, quorum_required));
            };
            ballot = next;
        }

        let votes_last_ballot: usize = group_states.values().map(|gs| gs.accepts).sum();
        // The cross tally counts every member's vote, this node's own included when it is a member that
        // runs a listener (its vote loops back) — so a lone member can read `quorum_short` here.
        end.spent = Some((last, votes_last_ballot));
        Err(ConsensusResult::Timeout {
            slot,
            ballots_tried:     config.max_ballots,
            votes_last_ballot,
            quorum_required,
        })
    }

    /// **Phase 1.** Promise `ballot` locally, ask `scope` to promise it, and collect promises until
    /// `ready` says the promisers form a quorum, a refusal arrives, or `timeout` elapses.
    ///
    /// Counts only [`PrepareAckTerm`](ConsensusMsg::PrepareAckTerm)s for this slot and ballot, from distinct
    /// acceptors (and, with trust slices, only declared ones), and decides the value with
    /// [`choose_after_prepare`]. A refusal at or above `ballot` ends the attempt: an acceptor has
    /// promised that ballot or a higher one to someone else.
    #[allow(clippy::too_many_arguments)]
    async fn prepare_phase(
        &self,
        vote_rx:   &mut mpsc::Receiver<Signal>,
        nack_rx:   &mut mpsc::Receiver<Signal>,
        scope:     &SignalScope,
        slot:      &Arc<str>,
        ballot:    u64,
        current:   &Bytes,
        ready:     &(dyn Fn(&AHashSet<NodeId>) -> bool + Sync),
        trust_set: Option<&AHashSet<u64>>,
        tag:       Option<&ElectorateTag>,
        timeout:   Duration,
        carry:     &Carry,
        // `Some`: `current` is this proposal's own value, and may go only if a quorum's clocks agree with this node's ([`Self::asks_clocks`]).
        bound_ms:  Option<u64>,
    ) -> Phase1 {
        let me = &self.task_ctx.node_id;
        let mut reports: Vec<AcceptReport> = Vec::new();
        let floor = self.floor(slot);
        // This node's own promise passes the electorate's gate like any other claim (P2 round 2, finding 1).
        let gate = tag.map(|t| &t.gate);
        // A carry ballot of a node that asks (CR30) keeps, beside each report, where the acceptance was made — this
        // node's own among them — and decides what it hears once the quorum has answered (`carry_hears`).
        let tagged = tag.filter(|t| t.carry.is_some() && self.asks_tagged()).map(|t| Arc::clone(&t.gate.group));
        let mut made_in: Vec<MadeIn> = Vec::new();
        match self.claim_gated(gate, || prepare_slot_tagged(&self.task_ctx.consensus_accepted, slot, ballot, me.id_hash(), floor)) {
            None => return Phase1::Closed,
            Some((PrepareOutcome::Refused { promised, .. }, _)) => return Phase1::Refused(promised),
            Some((PrepareOutcome::Promised(acc), own_made_in)) => {
                if let Some((b, a)) = acc {
                    let is_env = matches!(a, Accepted::Envelope(_));
                    reports.push(carry.report(slot, b, Some(a.digest()), a.value(), is_env));
                    made_in.push(own_made_in);
                }
            }
        }
        if !self.persist_acceptor(slot).await { return Phase1::Unrecorded; }
        let mut promisers: AHashSet<NodeId> = AHashSet::new();
        promisers.insert(me.clone());
        let mut clocks = bound_ms.map(|bound_ms| Clocks {
            bound_ms, asked_ms: mycelium_core::sim_seam::wall_now_ms(), agree: promisers.clone(), apart: AHashSet::new(), last: None, ahead: false, by_ms: 0,
        });
        // What this ballot may carry after these reports: see the end of this function.
        let choose = |mut reports: Vec<AcceptReport>, made_in: &[MadeIn]| {
            if let Some(group) = &tagged { reports = carry_hears(reports, made_in, group, &self.lineage(group)); }
            set_aside_finished(&mut reports, 0, false, self.ended(slot));
            phase1_choice(current, &reports, carry)
        };

        if !ready(&promisers) {
            // Publish the ballot before asking, so a proposer drawing its next one starts above it
            // rather than colliding on it.
            self.raise_ballot(&format!("{}{}", consensus_ns::BALLOT, &**slot), ballot).await;
            let prepare = match tag {
                Some(t) if tagged.is_some() => ConsensusMsg::CarryPrepareTagged {
                    slot: Arc::clone(slot), ballot, proposer: me.clone(), epoch: t.epoch, electorate: t.digest,
                    predecessor: t.carry.clone().unwrap_or_default(),
                },
                Some(t) if t.carry.is_some() => ConsensusMsg::CarryPrepare {
                    slot: Arc::clone(slot), ballot, proposer: me.clone(), epoch: t.epoch, electorate: t.digest,
                    predecessor: t.carry.clone().unwrap_or_default(),
                },
                Some(t) => ConsensusMsg::PrepareIn {
                    slot: Arc::clone(slot), ballot, proposer: me.clone(), epoch: t.epoch, electorate: t.digest,
                },
                None => ConsensusMsg::PrepareTerm { slot: Arc::clone(slot), ballot, proposer: me.clone() },
            };
            self.emit_async(
                Arc::from(consensus_kind::PROPOSE), scope.clone(),
                self.sign_payload(encode_consensus_msg(&prepare)),
            ).await;
            let ms = u64::try_from(timeout.as_millis()).unwrap_or(u64::MAX);
            let sleep = mycelium_core::sim_seam::sleep_ms("consensus.prepare", ms);
            tokio::pin!(sleep);
            loop {
                tokio::select! { biased;
                    // With a quorum's promises it waited for clocks that agree, and goes by what it has.
                    _ = &mut sleep => if ready(&promisers) { break } else { return Phase1::Short(promisers.len().saturating_sub(1)) },
                    Some(sig) = vote_rx.recv() => {
                        // A carry that asked for the group counts only the tagged answer; any other, only the
                        // untagged one — the two are never mixed in one quorum.
                        let ack = match self.decode_verify(&sig) {
                            Some(ConsensusMsg::PrepareAckTerm {
                                slot: s, ballot: b, voter, accepted_ballot, accepted_digest,
                                accepted, accepted_is_envelope, committed_digest, asked_by, at_ms,
                            }) if tagged.is_none() && asked_by == self.task_ctx.names.mine() => Some((s, b, voter, accepted_ballot, accepted_digest, accepted,
                                accepted_is_envelope, committed_digest, MadeIn::Unknown, at_ms)),
                            Some(ConsensusMsg::PrepareAckTagged {
                                slot: s, ballot: b, voter, accepted_ballot, accepted_digest,
                                accepted, accepted_is_envelope, committed_digest, made_in, asked_by,
                            }) if tagged.is_some() && asked_by == self.task_ctx.names.mine() => Some((s, b, voter, accepted_ballot, accepted_digest, accepted,
                                accepted_is_envelope, committed_digest, made_in, 0)),
                            _ => None,
                        };
                        match ack {
                            Some((s, b, voter, accepted_ballot, accepted_digest, accepted, accepted_is_envelope,
                                committed_digest, reported_in, at_ms)) => {
                                if s != *slot || b != ballot { continue; }
                                if let Some(ts) = trust_set
                                    && !ts.contains(&voter.id_hash()) { continue; }
                                // A live commit of a different value ends this proposal. The same value — a
                                // leased slot being renewed — is one promise like any other: no shortcut
                                // past the quorum, whose reports still decide. A carry ballot reads no
                                // record as decisive: the promiser's live record may be the predecessor's.
                                let current_raw = raw_of(current);
                                if tag.is_none_or(|t| t.carry.is_none())
                                    && let Some(d) = committed_digest.filter(|d| Some(*d) != current_raw.as_ref().map(value_digest)) {
                                    return Phase1::DecidedOtherwise(d);
                                }
                                if accepted_ballot > 0 {
                                    // A digest is always sent with an acceptance; a value without one is
                                    // checked against its own digest by `choose_after_prepare`.
                                    if accepted_digest.is_none() && accepted.is_none() {
                                        // An acceptance we cannot identify constrains us without telling
                                        // us how: do not count this promiser.
                                        continue;
                                    }
                                    reports.push(carry.report(slot, accepted_ballot, accepted_digest, accepted, accepted_is_envelope));
                                    made_in.push(reported_in);
                                }
                                if let Some(c) = &mut clocks { c.heard(voter.clone(), at_ms, mycelium_core::sim_seam::wall_now_ms()); }
                                promisers.insert(voter);
                            }
                            _ => continue,
                        }
                        if ready(&promisers) {
                            // The first quorum may hold the one acceptor whose clock is wrong. Then more are heard: until a quorum agrees, or a
                            // quorum does not. More promises are still a quorum, and the choice is over all of them. None of it for another's value.
                            let enough = clocks.as_ref().is_none_or(|c| ready(&c.agree) || ready(&c.apart))
                                || !matches!(choose(reports.clone(), &made_in), Phase1Choice::Keep);
                            if enough { break; }
                        }
                    }
                    Some(sig) = nack_rx.recv() => {
                        // On an electorate group a refusal moves this proposal only from a member (P2 round 2,
                        // finding 5): the sender is bound to the electorate, as votes are.
                        if tag.is_some_and(|t| !t.sent_by_member(&sig.sender)) { continue; }
                        match self.decode_verify(&sig) {
                            Some(ConsensusMsg::PromiseTerm { slot: s, seen_ballot, .. })
                                if s == *slot && seen_ballot >= ballot =>
                                return Phase1::Refused(seen_ballot),
                            Some(ConsensusMsg::Nack { slot: s, seen_ballot })
                                if s == *slot && seen_ballot > ballot =>
                                return Phase1::Refused(seen_ballot),
                            // A member of this proposal's electorate holds a **later** electorate (a genesis that
                            // superseded this one): this proposer is stale — stop, by name. A member behind it, or
                            // simply does not answer; a non-member's refusal is not evidence about this electorate at all.
                            Some(ConsensusMsg::StaleElectorate { slot: s, voter, epoch, electorate })
                                if s == *slot && tag.is_some_and(|t| t.knows_a_later_electorate(&voter, epoch, &electorate)) =>
                                return Phase1::Stale(epoch),
                            _ => {}
                        }
                    }
                }
            }
        }

        // `current` is the proposer's own value, or one adopted from a refusal; the reports decide
        // whether it may still be carried. Acceptances at or below the decided ballot belong to the
        // previous decision — but are set aside **only when this node can see that decision is
        // over**: it holds the committed entry and it is not live (a lease expired, a lock released).
        // `decided` and `committed` travel as separate keys, so a node can learn the floor before
        // the commit; filtering then would hide a live decision and let a second value commit
        // (second review, M1). Without the filter the worst case is re-committing the old value.
        //
        // Row A: a slot whose top decision record has ended — released, or its lease past — sets
        // aside every acceptance at or below that record's ballot (design §2.3). The record carries
        // its own ballot, so this needs neither the committed entry nor the decided floor.
        // A carry that asked for the group hears the successor's own acceptances when every report says where it
        // was made, and every report otherwise (`carry_hears`, CR30).
        let choice = choose(reports, &made_in);
        if let (Phase1Choice::Keep, Some(c)) = (&choice, &clocks) && !ready(&c.agree) {
            return Phase1::ClockApart(c.said());
        }
        Phase1::Ready(choice)
    }

    /// Evaluates quorum-by-count + topology gate. When both pass, dispatches
    /// the commit (emit `COMMIT`, write `consensus/committed/{slot}` and the
    /// `consensus/lease/{slot}` window when leased, record the decided ballot under
    /// `consensus/decided/{slot}`) and returns its receipt, `Some(Ok(..))`.
    /// Returns `None` when either gate fails — caller keeps collecting.
    ///
    /// Refuses to clobber a *different* live commitment that landed between the
    /// caller's supersession check and quorum being reached (a lost race with
    /// another proposer) — returns `Superseded` instead of overwriting.
    #[allow(clippy::too_many_arguments)]
    async fn try_commit_if_ready(
        &self,
        voters:      &AHashMap<NodeId, Option<LocalityPath>>,
        quorum_size: usize,
        group_name:  Option<&str>,
        scope:       &SignalScope,
        slot:        &Arc<str>,
        ballot:      u64,
        value:       &Bytes,
        ballot_key:  &str,
        commit_key:  &str,
        lease_ms:    Option<u64>,
        cert:        Option<&[Bytes]>,
    ) -> Option<Proposed> {
        if voters.len() < quorum_size { return None; }
        let (passes, _, _) = self.topology_check(voters, group_name);
        if !passes { return None; }

        if let Some(existing) = self.live_digest(slot)
            && raw_of(value).map(|r| value_digest(&r)) != Some(existing) {
                return Some(Err(ConsensusResult::Superseded {
                    slot:   Arc::clone(slot),
                    ballot: self.read_ballot(ballot_key),
                }));
            }
        // A genesis, a retirement or a completion: its certificate — the decided envelope and the signed votes
        // for it — goes into the store **before** the COMMIT leaves, so a node that learns the commit can verify
        // it (P2).
        let cert_at = crate::agent::electorate::parse_genesis_slot(slot).map(|(g, e)| crate::agent::electorate::cert_key(g, e))
            .or_else(|| crate::agent::electorate::parse_retire_slot(slot).map(crate::agent::electorate::retire_cert_key))
            .or_else(|| crate::agent::electorate::parse_carried_slot(slot).map(|(g, p)| crate::agent::electorate::carried_cert_key(g, p)))
            .or_else(|| crate::agent::electorate::parse_drop_slot(slot).map(|(g, p)| crate::agent::electorate::drop_cert_key(g, p)));
        let mut certified = Synced::Yes;
        if let (Some(votes), Some(key)) = (cert, cert_at) {
            let Ok(encoded) = mycelium_core::serde_fixint::to_vec(&(value.clone(), votes.to_vec())) else { return None; };
            let upd = self.set_async(&key, Bytes::from(encoded)).await;
            certified = self.persist_sync(slot, &upd, "electorate certificate").await;
        }
        Some(Ok(self.commit_decision(scope, slot, ballot, value, commit_key, lease_ms, certified).await))
    }

    /// **Commit the decision envelope `envelope` at `ballot`** (design §3) — both commit paths
    /// (`propose`, `cross_propose`) come through here.
    ///
    /// The decision record (and a large value's content-addressed key) is applied and put on stable
    /// storage **first**; then the legacy keys older readers read (`committed` = the caller's value, the
    /// 8-byte `lease`, `decided`); then the `CommitTerm` signal, which carries the whole envelope. A learner therefore never holds the decision without
    /// its window: the window is a field of the record, and every way the decision travels carries it.
    /// Returns the commit's receipt with the **envelope** as its value; `propose_receipt` / `cross_propose` translate.
    ///
    /// **What it claims about this node's disk** (`LocalDurability`), over every record above: `OnDisk` when each was
    /// written and synced; `Failed` when one was not, which says nothing was established and never that the bytes are
    /// absent; `Unknown` when the log had not answered for one within `wal_ack_timeout_ms` (#1152). The first record not
    /// established decides: the waiting ends there, and the records after it are handed to the log without a wait.
    /// `NotConfigured` when the node has no `[persistence]`, so nothing was promised. A node configured to persist whose
    /// WAL is not open wrote nothing, and is `Failed`: `persist_sync` answers `Synced::Yes` there, since it has no write
    /// to fail.
    ///
    /// `written` is what is known of a record written for this commit before it (an electorate certificate): part of the
    /// answer, and of the one wait.
    #[allow(clippy::too_many_arguments)]
    async fn commit_decision(
        &self,
        scope:      &SignalScope,
        slot:       &Arc<str>,
        ballot:     u64,
        envelope:   &Bytes,
        commit_key: &str,
        lease_ms:   Option<u64>,
        written:    Synced,
    ) -> crate::CommitReceipt {
        // Read before the first write: a WAL that opens during this commit did not take all of it.
        let wal_open = self.task_ctx.wal.get().is_some();
        let env = crate::consensus_life::Envelope::decode(envelope);
        let raw = env.as_ref().and_then(|e| e.value.clone()).unwrap_or_default();
        let mut persisted = written;
        if let Some(env) = &env {
            let (record, external) = env.stored();
            let sentinel = crate::consensus_life::sentinel_key(slot);
            if self.get(&sentinel).is_none() {
                let upd = self.set_async(&sentinel, Bytes::from_static(&crate::consensus_life::SENTINEL)).await;
                persisted = self.persist_next(persisted, slot, &upd, "decision sentinel").await;
            } else if self.task_ctx.wal.get().is_some_and(|w| w.uncovered_drops() > 0) {
                // In the store, and perhaps in no file: the log has dropped appends that no snapshot has covered, and the
                // sentinel may be one. Handed over again as it stands, at its own stamp.
                let held = self.task_ctx.kv_state.store.pin().get(sentinel.as_str()).map(|e| (e.data.clone(), e.timestamp));
                if let Some((Some(value), stamp)) = held {
                    let upd = mycelium_core::framing::make_gossip_update_stamped(
                        &self.task_ctx.node_id, self.task_ctx.default_ttl, Arc::from(sentinel.as_str()), value, false, stamp);
                    persisted = self.persist_next(persisted, slot, &upd, "decision sentinel").await;
                }
            }
            if let Some(v) = external {
                let upd = self.set_async(&crate::consensus_life::value_key(slot, &env.value_digest), v).await;
                persisted = self.persist_next(persisted, slot, &upd, "decision value").await;
            }
            // #1133 step 1 (E1): a record already at this ballot that is another decision is a same-ballot split; after
            // the write, this record is judged against the slot's others. Counted only — the write is unchanged.
            let wall = mycelium_core::sim_seam::wall_now_ms();
            let split = &self.task_ctx.split_decisions;
            split.before_write(&self.task_ctx, slot, ballot, env, crate::agent::split_decision::Door::Proposed, wall);
            let upd = self.set_async(&crate::consensus_life::record_key(slot, ballot), record).await;
            split.note_record(&self.task_ctx, slot, ballot, crate::agent::split_decision::Door::Proposed, wall);
            persisted = self.persist_next(persisted, slot, &upd, "decision record").await;
        }
        // The legacy keys: electorates read the committed one, `GET /consensus/{slot}` reports the lease. An adopted envelope keeps its
        // original window, so the legacy lease follows the envelope, not this proposer's config.
        let legacy_lease = match env.as_ref().map(|e| e.term) {
            Some(crate::consensus_life::Term::Lease { ms, .. }) => Some(ms),
            Some(crate::consensus_life::Term::Permanent) => None,
            None => lease_ms,
        };
        let committed_upd = self.set_async(commit_key, raw).await;
        persisted = self.persist_next(persisted, slot, &committed_upd, "committed slot").await;
        persisted = self.write_lease(persisted, slot, legacy_lease).await;
        if ballot > self.decided_floor(slot) {
            let upd = self.decided_update(slot, ballot);
            persisted = self.persist_next(persisted, slot, &upd, "decided ballot").await;
        }
        let commit_term = ConsensusMsg::CommitTerm {
            slot: Arc::clone(slot), ballot, envelope: envelope.clone(),
        };
        self.emit_async(
            Arc::from(consensus_kind::COMMIT), scope.clone(), self.sign_payload(encode_consensus_msg(&commit_term)),
        ).await;
        let durability = self.local_durability(wal_open, persisted);
        crate::CommitReceipt::new(Arc::clone(slot), envelope.clone(), ballot, durability)
    }

    /// Forces an already-applied record to stable storage (`append_sync` — `fdatasync` in every
    /// `SyncMode`); `what` names it in the log. A failure or an unknown is surfaced on a commit's
    /// receipt (`LocalDurability::Failed`, `Unknown`) rather than swallowed: the cluster commit
    /// already happened (COMMIT emitted, value applied), so the honest report is "committed, not
    /// known to be locally durable" — and an acceptor answers either by **not answering** (`persist_acceptor`).
    /// `Synced::Yes` when there is no WAL to write to — no promise was made here, and `commit_decision` says which case it is.
    async fn persist_sync(&self, slot: &str, upd: &crate::framing::GossipUpdate, what: &str) -> Synced {
        let Some(wal) = self.task_ctx.wal.get() else { return Synced::Yes; };
        match wal.append_sync(sync_entry_from(upd)).await {
            Ok(()) => Synced::Yes,
            Err(e) => {
                tracing::error!(
                    slot = %slot, error = %e,
                    "consensus: {what} was not established on this node's stable storage",
                );
                mycelium_core::persistence::wait_ran_out(&e).map_or(Synced::Failed, |w| Synced::Unknown { handed: w.handed_over })
            }
        }
    }

    /// [`persist_sync`](Self::persist_sync) for the next record of a set of which `so_far` is known; answers for the set.
    /// The first record not established decides, so the rest are handed over without waiting: a log that does not answer
    /// costs one bound, not one a record.
    async fn persist_next(&self, so_far: Synced, slot: &str, upd: &crate::framing::GossipUpdate, what: &str) -> Synced {
        if so_far != Synced::Yes {
            let taken = self.task_ctx.wal.get().is_none_or(|wal| wal.append_sync_unawaited(sync_entry_from(upd)));
            return match so_far {
                Synced::Unknown { handed } => Synced::Unknown { handed: handed && taken },
                other => other,
            };
        }
        self.persist_sync(slot, upd, what).await
    }

    /// The proposal ends here: the slot's next ballot would be above `u64::MAX` — its decided floor
    /// or ballot key is at the ceiling, which no history of a slot reaches by drawing one ballot per
    /// attempt, and a forged `consensus/decided/` entry does (the floor tripwire counts that). Until
    /// 2026-10-10 the draw was `… + 1`: a panic in a build with overflow checks — under the release
    /// profile's `panic = "abort"`, the node — and a wrap to ballot 0, refused below the floor,
    /// without them. A `Timeout`, named `ballot_exhausted` on the timeout metric and counted on
    /// this node's `SystemStats::consensus_ballot_space_exhausted`, with one `warn!`.
    fn ballots_exhausted(&self, slot: Arc<str>, ballots_tried: u32, quorum_required: usize) -> ConsensusResult {
        self.task_ctx.ballot_space_exhausted.fetch_add(1, std::sync::atomic::Ordering::Relaxed);
        #[cfg(feature = "metrics")]
        metrics::counter!("mycelium_consensus_timeouts_total", "reason" => "ballot_exhausted").increment(1);
        tracing::warn!(slot = %slot, "consensus: the slot's ballot space is exhausted (the next ballot would \
            exceed u64::MAX — a decided floor or ballot key at the ceiling); the proposal ends here");
        ConsensusResult::Timeout { slot, ballots_tried, votes_last_ballot: 0, quorum_required }
    }

    /// The attempt ends here: this node's own acceptor record did not reach stable storage, so
    /// nothing left this node and nothing can be in flight. Reported as a `Timeout` with reason
    /// `unrecorded` — the attempt was not made — rather than retried against a failing disk.
    fn unrecorded(&self, slot: Arc<str>, ballots_tried: u32, quorum_required: usize) -> ConsensusResult {
        #[cfg(feature = "metrics")]
        {
            metrics::counter!("mycelium_consensus_timeouts_total", "reason" => "unrecorded").increment(1);
            metrics::counter!("mycelium_consensus_unrecorded_total", "role" => "proposer").increment(1);
        }
        ConsensusResult::Timeout { slot, ballots_tried, votes_last_ballot: 0, quorum_required }
    }

    /// Writes (or clears) the epoch-lease window for `slot` at commit time.
    ///
    /// The **legacy** lease, which `GET /consensus/{slot}` reports. `Some(ms)` → write
    /// `consensus/lease/{slot}` (WAL-appended alongside the
    /// committed value). `None` → tombstone the one left by a previous leased commitment.
    ///
    /// Returns what is known of the commit's records with this one (`so_far` before it) — the commit
    /// receipt's `LocalDurability`.
    async fn write_lease(&self, so_far: Synced, slot: &Arc<str>, lease_ms: Option<u64>) -> Synced {
        let lease_key = format!("{}{}", consensus_ns::LEASE, &**slot);
        match lease_ms {
            Some(ms) => {
                let upd = self.set_async(&lease_key, encode_lease_ms(ms)).await;
                self.persist_next(so_far, slot, &upd, "lease for committed slot").await
            }
            None => {
                // The tombstone is on the same footing as the lease it clears: a restart that
                // replayed the old lease without it would expire the permanent commit for a reader
                // of the legacy keys. Written whether or not this node holds a lease.
                let upd = self.kv_delete(&lease_key);
                self.persist_next(so_far, slot, &upd, "lease tombstone for committed slot").await
            }
        }
    }

    /// Drives one ballot's `'collect` loop: accept votes (`VoteForValue`,
    /// with optional trust-slice filtering), accept
    /// nacks, re-evaluate quorum on opacity recompute, all until
    /// `deadline` expires. Returns the outcome.
    ///
    /// `voters` and `quorum_size` are passed `&mut` so callers can read
    /// final state after a `Timeout` outcome (for the
    /// `TopologyUnsatisfied`-vs-`Timeout` decision at the end of
    /// `propose`).
    #[allow(clippy::too_many_arguments)]
    async fn collect_one_ballot(
        &self,
        voters:           &mut AHashMap<NodeId, Option<LocalityPath>>,
        quorum_size:      &mut usize,
        vote_rx:          &mut mpsc::Receiver<Signal>,
        nack_rx:          &mut mpsc::Receiver<Signal>,
        opaque_rx:        &mut Option<mpsc::Receiver<Signal>>,
        deadline:         time::Instant,
        slot:             &Arc<str>,
        ballot:           u64,
        value:            &Bytes,
        scope:            &SignalScope,
        ballot_key:       &str,
        commit_key:       &str,
        group_name:       Option<&str>,
        trust_set:        Option<&AHashSet<u64>>,
        opaque_recompute: Option<&OpaqueRecompute>,
        lease_ms:         Option<u64>,
        tag:              Option<&ElectorateTag>,
        mut cert:         Option<&mut Vec<Bytes>>,
    ) -> BallotOutcome {
        let sleep = time::sleep_until(deadline);
        tokio::pin!(sleep);

        loop {
            tokio::select! { biased;
                _ = &mut sleep => return BallotOutcome::Timeout,
                Some(sig) = vote_rx.recv() => {
                    // **Only a vote bound to this value counts.** Counting one for its (slot, ballot) and voter
                    // alone risks counting a vote cast for a *different* value at the same ballot — which two
                    // concurrent proposers reach by construction, because ballots are drawn from a
                    // shared KV key and a vote can reach a proposer it was not cast for. Sent at the
                    // proposal's scope (a plain group's, `phase2_vote_scope`), it reaches every member with a
                    // proposal in flight. Sent to the proposer (#874) it still
                    // reaches every other proposal in flight on that node — they share the kind's
                    // stream — and a relay rewriting the scope (a
                    // frame field, not signed) still broadcasts one. Addressing narrows who receives
                    // a vote; only the digest makes counting it safe. The acceptor's `may_cast_vote` stops a
                    // voter accepting twice; it cannot stop the counting. See `ConsensusMsg::VoteForValue`.
                    let want = value_digest(value);
                    let (s, b, voter, locality) = match self.decode_verify(&sig) {
                        Some(ConsensusMsg::VoteForValue {
                            slot: s, ballot: b, voter, value_digest: d, locality, asked_by,
                        }) if d == want && asked_by == self.task_ctx.names.mine() => (s, b, voter, locality),
                        _ => continue,
                    };
                    if s == *slot && b == ballot {
                        // Trust-slice filtering: only count votes from declared peers.
                        if let Some(ts) = trust_set
                            && !ts.contains(&voter.id_hash()) { continue; }
                        if let Some(c) = cert.as_deref_mut() && !voters.contains_key(&voter) {
                            c.push(sig.payload.clone());
                        }
                        voters.insert(voter, locality);
                        if let Some(res) = self.try_commit_if_ready(
                            voters, *quorum_size, group_name,
                            scope, slot, ballot, value, ballot_key, commit_key, lease_ms, cert.as_deref().map(Vec::as_slice),
                        ).await {
                            return BallotOutcome::Committed(res);
                        }
                        // Quorum count met but topology gate failed — keep
                        // collecting until timeout in case a more diverse voter
                        // arrives. (try_commit_if_ready returned None.)
                    }
                }
                Some(sig) = nack_rx.recv() => {
                    // On an electorate group only a member's refusal moves this ballot (P2 round 2, finding 5).
                    if tag.is_some_and(|t| !t.sent_by_member(&sig.sender)) { continue; }
                    match self.decode_verify(&sig) {
                        // A `PromiseTerm` refuses **and reports**: the proposer must adopt the accepted
                        // value at the next ballot instead of retrying with its own.
                        Some(ConsensusMsg::PromiseTerm {
                            slot: s, seen_ballot, accepted_ballot, accepted, accepted_is_envelope,
                        }) if s == *slot && seen_ballot >= ballot =>
                            return BallotOutcome::NackHigher(
                                seen_ballot, accepted.map(|v| (accepted_ballot, v, accepted_is_envelope))),
                        Some(ConsensusMsg::Nack { slot: s, seen_ballot })
                            if s == *slot && seen_ballot >= ballot =>
                            return BallotOutcome::NackHigher(seen_ballot, None),
                        Some(ConsensusMsg::StaleElectorate { slot: s, voter, epoch, electorate })
                            if s == *slot && tag.is_some_and(|t| t.knows_a_later_electorate(&voter, epoch, &electorate)) =>
                            return BallotOutcome::Stale(epoch),
                        _ => {}
                    }
                }
                // Re-evaluate quorum when a member turns opaque mid-ballot.
                // BOUNDARY_OPAQUE means the sender is now excluded from active_members,
                // shrinking the quorum threshold. If we already have enough votes, commit.
                Some(_) = async {
                    match opaque_rx.as_mut() {
                        Some(rx) => rx.recv().await,
                        None => std::future::pending().await,
                    }
                } => {
                    if let Some(or) = opaque_recompute {
                        let opaque = (or.count_opaque)();
                        let active = or.total_members.saturating_sub(opaque).max(1);
                        *quorum_size = if or.config_quorum > 0 { or.config_quorum } else { active / 2 + 1 };
                        if let Some(res) = self.try_commit_if_ready(
                            voters, *quorum_size, group_name,
                            scope, slot, ballot, value, ballot_key, commit_key, lease_ms, cert.as_deref().map(Vec::as_slice),
                        ).await {
                            return BallotOutcome::Committed(res);
                        }
                    }
                }
            }
        }
    }
}

/// What a proposer carries into phase 1 besides its current value (row A): its **own** envelope —
/// whose term and token wrap a legacy acceptance it must adopt (design §4, §7) — and the lineage it is
/// renewing, if any.
pub(crate) struct Carry {
    pub(crate) own:      crate::consensus_life::Envelope,
    pub(crate) renewing: Option<u64>,
    /// The term a **legacy** acceptance is wrapped in when adopted: this proposal's own lease, or —
    /// when this proposal is permanent — a lease of [`LEGACY_ADOPTION_LEASE_MS`]. Never permanent: an
    /// adopted legacy value has no original proposer in the scheme to release it, so a permanent wrap
    /// would make it unreleasable (the review of `ee3d9e4b`, finding 1). Fixed once per proposal, so two
    /// promisers reporting one legacy acceptance wrap it identically.
    pub(crate) legacy_term: crate::consensus_life::Term,
}

/// The window an adopted legacy value gets when the adopter asked for permanence — the default leader
/// lease (30 s): long enough for the value's holder to re-elect itself the upgraded way.
pub(crate) const LEGACY_ADOPTION_LEASE_MS: u64 = 30_000;

impl Carry {
    /// One acceptor's report as an [`AcceptReport`] over envelope bytes: an envelope as it is; a legacy
    /// value wrapped in an envelope with this proposer's term and token, lineage = the ballot it was
    /// accepted at — deterministic, so two promisers reporting one legacy acceptance agree; an
    /// acceptance known only by digest stays a digest (and blocks unless it is this proposal's).
    pub(crate) fn report(&self, slot: &str, ballot: u64, digest: Option<[u8; 32]>, value: Option<Bytes>, is_envelope: bool) -> AcceptReport {
        match (value, is_envelope) {
            (Some(env), true) => (ballot, value_digest(&env), Some(env)),
            (Some(raw), false) => {
                let wrapped = crate::consensus_life::Envelope::wrap_legacy(
                    slot, raw, self.legacy_term, self.own.proposer.clone(), self.own.token, ballot,
                ).encode();
                (ballot, value_digest(&wrapped), Some(wrapped))
            }
            (None, _) => (ballot, digest.unwrap_or([0u8; 32]), None),
        }
    }
}

impl Carry {
    /// Whether `env` is an acceptance of the lineage this proposal renews — this proposer's own live
    /// decision, which a renewal replaces rather than adopts (design §4).
    fn renews(&self, env: &Bytes) -> bool {
        self.renewing.is_some_and(|l| crate::consensus_life::Envelope::decode(env)
            .is_some_and(|e| e.lineage == l && e.proposer == self.own.proposer))
    }
}

/// **The phase-1 rule, as this proposer applies it** — pure, so it is tested on its own.
///
/// A renewal (design §4, Q2) replaces this proposer's own live decision with a new one of the same
/// lineage, but only when the **highest** acceptance the promise quorum reports is that lineage. It is
/// decided on the full report set (review D1): dropping the own-lineage reports and adopting the best of
/// the rest let a renewal adopt a *lower* value over its own higher decided acceptance; and a renewal
/// whose own lineage is reported **below** a foreign acceptance must adopt the foreign one, as any
/// proposer does. Otherwise [`choose_after_prepare`].
pub(crate) fn phase1_choice(current: &Bytes, reports: &[AcceptReport], carry: &Carry) -> Phase1Choice {
    if carry.renewing.is_some() && top_is_renewed_lineage(reports, carry) {
        return Phase1Choice::Keep;
    }
    choose_after_prepare(current, reports)
}

/// Whether every report at the highest reported ballot is an acceptance of the lineage `carry` renews
/// (and there is at least one) — the only case in which a renewal keeps its own new envelope.
fn top_is_renewed_lineage(reports: &[AcceptReport], carry: &Carry) -> bool {
    let Some(top) = reports.iter().map(|r| r.0).max() else { return false };
    reports.iter().filter(|r| r.0 == top).all(|r| r.2.as_ref().is_some_and(|b| carry.renews(b)))
}

/// What a proposal that found a live decision of `existing` (its value's digest) reports: [`ConsensusResult::AlreadyDecided`]
/// when that decision is of this proposal's own value — the caller's, inside its envelope or bare — and
/// [`ConsensusResult::Superseded`] when it is another's (ER29, R11-06). Called only where the proposal stops at the live
/// decision: never for a lease renewal or a carry ballot, which do not stop there. `asked` is the digest of the value the
/// **caller** asked for, not of the one the proposal carries by then, which phase 1 may have adopted from a rival.
fn live_decision_refusal(slot: Arc<str>, existing: &[u8; 32], asked: &[u8; 32], ballot: u64) -> ConsensusResult {
    if asked == existing {
        ConsensusResult::AlreadyDecided { slot, ballot }
    } else {
        ConsensusResult::Superseded { slot, ballot }
    }
}

/// The caller's value inside a decision envelope; `None` for bytes that are not an envelope.
pub(crate) fn raw_of(envelope: &Bytes) -> Option<Bytes> {
    crate::consensus_life::Envelope::decode(envelope).and_then(|e| e.value)
}

/// Phase 1's reports, with the previous decision's acceptances (at or below `floor`) set aside —
/// **only** when this node sees that decision is `over`; see `ConsensusEngine::prepare_phase`.
///
/// `ended` is the ballot of a decision this node's lifecycle record says is over ([`ended_at`], row
/// A); acceptances at or below it are set aside whatever `floor` and `over` say.
pub(crate) fn set_aside_finished(reports: &mut Vec<AcceptReport>, floor: u64, over: bool, ended: u64) {
    let finished = ended.max(if over { floor } else { 0 });
    reports.retain(|r| r.0 > finished);
}


/// How a proposal's latest ballot attempt ended — what its timeout is labelled by.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
#[cfg_attr(not(any(feature = "metrics", test)), allow(dead_code))]
enum LastAttempt {
    /// No attempt ran (`max_ballots = 0`).
    None,
    /// The prepare phase timed out with `others` acceptors besides this node promising.
    Prepare { others: usize },
    /// A quorum promised, but its highest acceptance is known only by digest and is not this value.
    Blocked,
    /// An acceptor had promised this ballot or a higher one to someone else, whichever phase it said so in, or this node's
    /// own acceptor refused the claim — another proposer is ahead.
    Contended,
    /// The voting phase ran; the timeout's count of other voters decides.
    Vote,
}

/// What a proposal's ballot loop leaves for [`ConsensusEngine::settle`]: enough to tell this proposal's decision from any
/// other in the slot, how its last ballot ended, and what it may still spend on waiting for others.
struct Ending {
    /// When the call began, and how long after it the proposal may still wait for a rival (`ConsensusConfig::rival_wait`).
    began:   std::time::Instant,
    may:     Duration,
    /// The envelope this proposal built for the caller's value; `None` when it was refused before its first ballot.
    own:     Option<crate::consensus_life::Envelope>,
    /// The live decision that stood when it was built, and whether this proposal renews it: a lease on the same value.
    stood:   Option<crate::consensus_life::Envelope>,
    renews:  bool,
    /// The ballots begun, and the quorum they needed.
    ballots: u32,
    quorum:  usize,
    /// `ConsensusConfig::counted_here`.
    counted_here: bool,
    /// Whether this node's own acceptor accepted that envelope during this proposal. Local evidence, which no record a
    /// member writes can supply (#1116).
    claimed: bool,
    /// Set once every ballot is spent: how the last one ended, and how many others answered it.
    spent:   Option<(LastAttempt, usize)>,
}

impl Ending {
    fn new(may: Duration) -> Self {
        Self {
            began: mycelium_core::sim_seam::mono_instant(), may, own: None, stood: None, renews: false, ballots: 0, quorum: 0,
            counted_here: false, claimed: false, spent: None,
        }
    }

    fn of(config: &ConsensusConfig) -> Self {
        Self { counted_here: config.counted_here, ..Self::new(config.rival_wait) }
    }

    /// The proposal is about to draw its first ballot, for `own`.
    fn proposes(&mut self, engine: &ConsensusEngine, slot: &str, own: &crate::consensus_life::Envelope, leased: bool, quorum: usize) {
        use crate::consensus_life::SlotView;
        self.own = Some(own.clone());
        self.quorum = quorum;
        if let SlotView::Top(top) = crate::consensus_life::read_slot(&engine.task_ctx.kv_state, slot, mycelium_core::sim_seam::wall_now_ms())
            && !top.ended { self.stood = Some(top.env); }
        self.renews = leased && engine.live_digest(slot) == Some(own.value_digest);
    }

    /// What is left of the time this proposal may wait for others.
    fn left(&self) -> Duration { self.may.saturating_sub(mycelium_core::sim_seam::mono_elapsed(&self.began)) }

    /// Count a proposal that ran out of ballots, by why ([`timeout_reason`]). Nothing for one that ended earlier: its
    /// own exit counted it.
    fn count_timeout(&self) {
        #[cfg(feature = "metrics")]
        if let Some((last, others)) = self.spent {
            metrics::counter!("mycelium_consensus_timeouts_total", "reason" => timeout_reason(last, others)).increment(1);
        }
    }
}

/// Why a proposal timed out, as `mycelium_consensus_timeouts_total` labels it — by **how many other
/// acceptors answered**, not by which phase the attempt ended in (the review of #579: since 2.30.0 every
/// attempt starts with a prepare phase, so a partition ends there too). `others` is the count for a
/// voting attempt; a prepare attempt carries its own.
///
/// `no_voters` — nobody else answered: a partition. `promise_short` — some promised, too few. `quorum_short` — some voted, too few.
/// `contended` — another proposer is ahead. `blocked` — the slot's top acceptance is known only by digest.
#[cfg(any(feature = "metrics", test))]
fn timeout_reason(last: LastAttempt, others: usize) -> &'static str {
    match last {
        LastAttempt::Prepare { others: 0 } | LastAttempt::None => "no_voters",
        LastAttempt::Prepare { .. } => "promise_short",
        LastAttempt::Blocked => "blocked",
        LastAttempt::Contended => "contended",
        LastAttempt::Vote if others == 0 => "no_voters",
        LastAttempt::Vote => "quorum_short",
    }
}

/// A commit of a value other than `asked` becomes `Superseded` — see `ConsensusEngine::propose_receipt`.
///
/// Row A: the committed value is a decision envelope; what the caller receives is the value inside it,
/// and "its own" means that value is the one it asked for (an adoption of another's value is
/// `Superseded`; a bare value — a test's — is compared as it is).
fn own_or_superseded(proposed: Proposed, asked: &Bytes) -> Proposed {
    let mut receipt = proposed?;
    let raw = raw_of(&receipt.value).unwrap_or_else(|| receipt.value.clone());
    if raw != *asked {
        return Err(ConsensusResult::Superseded { slot: receipt.slot, ballot: receipt.ballot });
    }
    receipt.value = raw;
    Ok(receipt)
}

/// What a proposal came to inside the engine: the commit's receipt, or the outcome that is **not** a commit. The error
/// is never [`ConsensusResult::Committed`]: a commit is built in one place, `ConsensusEngine::commit_decision`, and it
/// builds a receipt — so no path can report one without saying what it established on this node's disk.
pub(crate) type Proposed = Result<crate::CommitReceipt, ConsensusResult>;

/// A proposal's outcome without the receipt's durability, for the verbs that answer a [`ConsensusResult`].
pub(crate) fn outcome(proposed: Proposed) -> ConsensusResult {
    match proposed {
        Ok(r) => ConsensusResult::Committed { slot: r.slot, value: r.value, ballot: r.ballot },
        Err(other) => other,
    }
}

/// One group's tally in a cross-group proposal, per ballot attempt.
struct CrossState {
    members:     ahash::AHashSet<NodeId>,
    quorum_frac: f32,
    accepts:     usize,
    seen:        ahash::AHashSet<NodeId>, // distinct voters this attempt — each counts once
}

impl CrossState {
    /// A new ballot: its votes start from nothing. Clearing only `accepts` — as before the review of
    /// #579 — left last ballot's voters in `seen`, so a retry whose voters had voted before could never
    /// reach quorum, and its timeout read as nobody answering.
    fn begin_attempt(&mut self) {
        self.accepts = 0;
        self.seen.clear();
    }

    /// Counts `voter` once per attempt — a re-delivered vote must not inflate the tally.
    fn count(&mut self, voter: &NodeId) {
        if self.seen.insert(voter.clone()) {
            self.accepts += 1;
        }
    }
}

/// The other proposers a proposal hears of while it runs, from the prepares they send: read only once it has lost a ballot.
/// A tap, so it bears no load of this node's; what it loses when full costs a proposer no more than its stand-back.
struct Rivals {
    tap:     mpsc::Receiver<Signal>,
    /// The highest `(ballot, proposer)` heard for the slot.
    highest: (u64, u64),
}

impl Rivals {
    fn listen(ctx: &TaskCtx) -> Self {
        Self { tap: ctx.signal_handlers.register_tap(Arc::from(consensus_kind::PROPOSE), 64), highest: (0, 0) }
    }

    fn hear(&mut self, engine: &ConsensusEngine, slot: &str) {
        while let Ok(sig) = self.tap.try_recv() {
            // A signature is checked only on a message that names the slot at all.
            if !sig.payload.windows(slot.len().max(1)).any(|w| w == slot.as_bytes()) { continue; }
            let Some(
                ConsensusMsg::PrepareTerm { slot: s, ballot, proposer } | ConsensusMsg::PrepareIn { slot: s, ballot, proposer, .. }
                | ConsensusMsg::CarryPrepare { slot: s, ballot, proposer, .. } | ConsensusMsg::CarryPrepareTagged { slot: s, ballot, proposer, .. },
            ) = engine.decode_verify(&sig) else { continue };
            if &*s == slot && proposer != engine.task_ctx.node_id { self.highest = self.highest.max((ballot, proposer.id_hash())); }
        }
    }
}

/// The longest a proposer stands back between two ballots ([`ConsensusEngine::stand_back`]). It has to outlast the ballot
/// of the rival it waits for, whose prepare, vote and commit cross the fleet in 0.2 s at the median and under 0.8 s at p95
/// on a loaded machine: of 240 contended elections, 40 had no leader with 100 ms and 13 with 500 ms, before proposers were
/// also ordered by the prepares they hear (#882). It is what a rival that died costs, once for each ballot but the last.
pub(crate) const STAND_BACK_MAX: Duration = Duration::from_millis(500);
/// How often it looks whether the rival is done.
const STAND_BACK_POLL_MS: u64 = 10;

/// What a single try for a lock may spend waiting for other acquirers: a stand-back after each ballot but the last, and
/// no more, so a lock that is free or held costs what it did.
pub(crate) const SINGLE_TRY_RIVAL_WAIT: Duration = STAND_BACK_MAX.saturating_mul(2);

/// How often [`ConsensusEngine::settle`] reads the slot while it waits.
const DECISION_POLL_MS: u64 = 25;

/// The random pause before a ballot retry — breaks lock-step livelock between proposers that
/// increment their ballots in unison. Through the replay seam, so a recording replays its draws.
async fn ballot_retry_pause(jitter_ms: u64) {
    if jitter_ms > 0 {
        let jitter = mycelium_core::sim_seam::rng_u64_below("consensus.ballot_jitter", jitter_ms);
        mycelium_core::sim_seam::sleep_ms("consensus.ballot_jitter", jitter).await;
    }
}

/// Outcome of `ConsensusEngine::prepare_phase`.
enum Phase1 {
    /// A quorum promised; the choice says what this ballot may carry.
    Ready(Phase1Choice),
    /// A promiser holds a live commit of a different value for the slot: that value's digest.
    DecidedOtherwise([u8; 32]),
    /// An acceptor has promised this ballot (to another proposer) or a higher one.
    Refused(u64),
    /// No quorum promised within the timeout; carries how many acceptors **other than this node** did.
    Short(usize),
    /// This node's own promise did not reach stable storage, so the attempt stops before anything
    /// leaves: a promise a restart forgets is one this node can break.
    Unrecorded,
    /// A member of the proposal's electorate answered for another epoch (P2): carries the epoch it holds.
    Stale(u64),
    /// This node's own promise was refused by its electorate gate (P2): the group closed here, or the electorate it
    /// named or the genesis attempt was overtaken here, since the door.
    Closed,
    /// A quorum promised, and this proposal's own value may go, but no quorum's clocks agree with this node's: by how much they differ.
    ClockApart(Arc<str>),
}

/// [`ConsensusResult::ClockApart`], said in the log too: the caller may be a program that only tries again.
fn clock_apart(slot: Arc<str>, detail: Arc<str>) -> ConsensusResult {
    tracing::warn!(%slot, "nothing is proposed: {detail}");
    ConsensusResult::ClockApart { slot, detail }
}

/// The acceptors of one ballot whose clocks agree with the proposer's, and the others ([`ConsensusResult::ClockApart`]).
struct Clocks {
    bound_ms: u64,
    asked_ms: u64,
    agree:    AHashSet<NodeId>,
    apart:    AHashSet<NodeId>,
    /// The last one that is apart, whether it is ahead of this node, and by how much.
    last:     Option<NodeId>,
    ahead:    bool,
    by_ms:    u64,
}

impl Clocks {
    fn heard(&mut self, voter: NodeId, at_ms: u64, now_ms: u64) {
        // The answer was given at some time between the question and now. `at_ms` is whatever the other node wrote.
        let (ahead, by) = if at_ms > now_ms { (true, at_ms - now_ms) } else { (false, self.asked_ms.saturating_sub(at_ms)) };
        if by <= self.bound_ms {
            self.agree.insert(voter);
        } else {
            self.last = Some(voter.clone());
            self.apart.insert(voter);
            (self.ahead, self.by_ms) = (ahead, by);
        }
    }

    fn said(&self) -> Arc<str> {
        let (way, by) = (if self.ahead { "behind" } else { "ahead of" }, self.by_ms / 1_000);
        let of = self.last.as_ref().map_or_else(String::new, |n| format!(" {n}'s"));
        Arc::from(format!(
            "this node's clock is {by} s {way}{of}: one of the two must be set right. {} acceptors differ from this node by more than {} s and {} agree, itself among them, \
             which is no quorum",
            self.apart.len(), self.bound_ms / 1_000, self.agree.len()))
    }
}

/// Outcome of `ConsensusEngine::collect_one_ballot`.
enum BallotOutcome {
    /// Quorum + topology gate satisfied: the commit dispatched, or refused at a live decision of another value.
    Committed(Proposed),
    /// A refusal arrived with a strictly higher seen_ballot. Caller must
    /// re-issue at `>= seen_ballot + 1` to win on the next attempt — and, if the refusal was a
    /// [`PromiseTerm`](ConsensusMsg::PromiseTerm) reporting an accepted value, must **adopt that value**
    /// rather than retry with its own. Carries the highest `(accepted_ballot, accepted_value)`
    /// this attempt learned of, or `None` when nothing was reported.
    NackHigher(u64, Option<(u64, Bytes, bool)>),
    /// `phase1_timeout` elapsed. Caller may retry or surface TopologyUnsatisfied
    /// based on whether voters reached quorum-by-count.
    Timeout,
    /// A member of the proposal's electorate answered for another epoch (P2).
    Stale(u64),
}

// ── Wire encoding ─────────────────────────────────────────────────────────────

pub(crate) fn encode_consensus_msg(msg: &ConsensusMsg) -> Bytes {
    Bytes::from(mycelium_core::serde_fixint::to_vec(msg).unwrap_or_default())
}

pub(crate) fn decode_consensus_msg(bytes: &Bytes) -> Option<ConsensusMsg> {
    mycelium_core::serde_fixint::from_slice(bytes).ok()
}

/// Binds a signed consensus message's claimed authority to the verified signer: a node may only
/// PROPOSE and VOTE **as itself**. A signature proves who produced the bytes, not that the identity
/// named *inside* the message is that node — so without this check one node holding one valid key
/// could sign N votes each naming a different `voter` and forge a quorum (audit 2026-07-15 pass 2).
/// `CommitTerm`, `PromiseTerm` and `Nack` carry no per-node authority field and are not bound here: a fully Byzantine-safe
/// commit needs a quorum certificate, which is out of scope — Mycelium is CFT, not BFT. This closes
/// the vote/propose *impersonation* vector, not all insider misbehaviour.
///
/// LIMITATION (audit 2026-07-15 pass 3): this bind is only as strong as the `signer → key` map it
/// verifies against, and that map (`peer_keys` / the `sys/identity/{node}` KV entry) is populated
/// from *unauthenticated* Layer-I gossip under the detection-not-prevention model. A **compromised
/// admitted** node can LWW-overwrite `sys/identity/{victim}` to append its own key to the victim's
/// verifying set and then sign votes as the victim — defeating this bind. That is a Byzantine-insider
/// attack, outside the CFT-not-BFT threat model; closing it needs authenticated identity-rotation
/// writes (mirroring how `sys/revocation/` validates signatures at read) and is tracked as a
/// follow-up. The bind still prevents impersonation among honest nodes and by any node that does not
/// hold a key present in the (possibly poisoned) target set — do not read it as insider-proof.
///
/// Only the `tls` decode path calls this (signed frames exist only with `tls`); it stays
/// compiled under `test` so the impersonation gates run in every feature set.
#[cfg(any(feature = "tls", test))]
fn signer_authorized(msg: &ConsensusMsg, signer: &NodeId) -> bool {
    match msg {
        ConsensusMsg::VoteForValue { voter, .. }     => voter == signer,
        ConsensusMsg::PrepareTerm { proposer, .. }   => proposer == signer,
        ConsensusMsg::PrepareAckTerm { voter, .. }   => voter == signer,
        ConsensusMsg::ProposeTerm { proposer, .. }   => proposer == signer,
        ConsensusMsg::PrepareIn { proposer, .. }     => proposer == signer,
        ConsensusMsg::ProposeIn { proposer, .. }     => proposer == signer,
        ConsensusMsg::StaleElectorate { voter, .. }  => voter == signer,
        ConsensusMsg::CarryManifestRequest { proposer, .. } => proposer == signer,
        ConsensusMsg::CarryPrepare { proposer, .. } => proposer == signer,
        ConsensusMsg::CarryPropose { proposer, .. } => proposer == signer,
        ConsensusMsg::CarryManifestPage { voter, .. } => voter == signer,
        ConsensusMsg::CarryPrepareTagged { proposer, .. } => proposer == signer,
        ConsensusMsg::PrepareAckTagged { voter, .. } => voter == signer,
        ConsensusMsg::Nack { .. } | ConsensusMsg::PromiseTerm { .. } | ConsensusMsg::CommitTerm { .. } => true,
    }
}

/// Acceptor anti-equivocation rule (single-decree safety): a voter must never accept two DIFFERENT
/// values at the same ballot. Returns `true` if this node may cast a vote for `(ballot, value)` given
/// the highest ballot it has voted at (`local_ballot`) and the value it accepted there (`prior_value`,
/// `None` if it has not voted this slot). At a strictly higher ballot it may always vote; at the same
/// ballot only for the *same* value (idempotent re-vote); at a lower ballot never. Without this, two
/// proposers racing the same fresh slot both get a ballot-1 vote from an overlapping voter and both
/// reach quorum with different values (audit 2026-07-15 pass 2).
/// The durable acceptor record's key for `slot` on this node.
#[cfg(feature = "consensus")]
pub(crate) fn accepted_key(node: &NodeId, slot: &str) -> String {
    format!("{}{}/{}", mycelium_core::signal::kv_ns::CONSENSUS_ACCEPTED, node, slot)
}

/// The ballot after `above`, or `None` when `above` is `u64::MAX` — every ballot draw goes through
/// here, so the ballot space ends in a named refusal ([`ConsensusEngine::ballots_exhausted`]) rather
/// than an overflow.
#[cfg(feature = "consensus")]
pub(crate) fn next_ballot(above: u64) -> Option<u64> {
    above.checked_add(1)
}

/// How far a decided floor may sit above every ballot this node has observed for its slot before
/// the floor's tripwire counts it: `2^32`.
///
/// Why this bound. A ballot is drawn one attempt at a time — `max(ballot key, floor) + 1` — so a
/// legitimate floor can exceed what this node has seen only by the attempts it missed: a node that
/// joined late, or whose copy of the ballot key lags the decided key it arrived with (two gossip
/// messages, no ordering between them). Missing `2^32` attempts on one slot is ~49 days of one
/// attempt per millisecond, which no slot's history contains; a forged floor near `u64::MAX`, the
/// value that exhausts the ballot space, is `2^63` or more past anything observed. A forged floor
/// *inside* the margin is not counted — and is also harmless: proposers draw above it.
#[cfg(feature = "consensus")]
pub(crate) const DECIDED_FLOOR_ANOMALY_MARGIN: u64 = 1 << 32;

/// The `promised_to` of a shrunk acceptor state (row A, C2): no proposer's `id_hash`, so the floor
/// refuses a prepare **and** an accept at the ended ballot itself — a promise to "nobody" at `e`
/// (a `None` there would admit any proposer at `e`, which is how a pre-2.30.0 record reads).
#[cfg(feature = "consensus")]
pub(crate) const FLOOR_SENTINEL: u64 = u64::MAX;

/// How many slots one collection pass examines (a record scan each) — the review's D3 bound on the
/// pass's synchronous work, whatever the history.
#[cfg(feature = "consensus")]
pub(crate) const ACCEPTOR_COLLECT_SCAN: usize = 1024;

/// How often a consensus listener collects acceptor state whose decision is over (row A, C2).
#[cfg(feature = "consensus")]
pub(crate) const ACCEPTOR_COLLECT_INTERVAL_MS: u64 = 60_000;

/// How many finished slots one collection pass collects at most (each costs up to two fsyncs); the
/// rest wait for the next tick (the adversarial review of #600, finding 4).
#[cfg(feature = "consensus")]
pub(crate) const ACCEPTOR_COLLECT_BUDGET: usize = 64;

/// How many slots the ballot tripwire remembers as anomalous (one `warn!` and one count each).
#[cfg(feature = "consensus")]
pub(crate) const ANOMALY_SLOTS_CAP: usize = 4096;

/// How many slots' verified COMMIT ballots this node keeps as tripwire evidence.
#[cfg(feature = "consensus")]
pub(crate) const VERIFIED_BALLOTS_CAP: usize = 65_536;

/// Whether `floor` is further than [`DECIDED_FLOOR_ANOMALY_MARGIN`] above `observed`, the highest
/// ballot this node has seen for the slot.
#[cfg(feature = "consensus")]
pub(crate) fn decided_floor_is_implausible(floor: u64, observed: u64) -> bool {
    floor.saturating_sub(observed) > DECIDED_FLOOR_ANOMALY_MARGIN
}

/// Encode the pre-2.30.0 acceptance-only record, `ballot(8, LE) ‖ digest(32)` — kept so the tests
/// can write one and check that [`decode_acceptor`] still reads it.
#[cfg(all(feature = "consensus", test))]
pub(crate) fn encode_accepted(ballot: u64, digest: [u8; 32]) -> Bytes {
    let mut v = Vec::with_capacity(40);
    v.extend_from_slice(&ballot.to_le_bytes());
    v.extend_from_slice(&digest);
    Bytes::from(v)
}

/// Decode a durable acceptor record. Anything malformed is **no record** — never a partial one,
/// because a half-understood memory is worse than an absent one: it would refuse votes it cannot
/// justify.
#[cfg(feature = "consensus")]
pub(crate) fn decode_accepted(bytes: &[u8]) -> Option<(u64, [u8; 32])> {
    if bytes.len() != 40 { return None; }
    let ballot = u64::from_le_bytes(bytes[..8].try_into().ok()?);
    let mut d = [0u8; 32];
    d.copy_from_slice(&bytes[8..40]);
    Some((ballot, d))
}

/// Encode the whole acceptor state for a slot — the promise as well as the acceptance:
/// `0x02 ‖ promised(8) ‖ has_proposer(1) ‖ promised_to(8) ‖ has_accepted(1) ‖ accepted_ballot(8) ‖
/// digest(32) ‖ value(rest, optional)`.
///
/// A promise a restart forgets is one the acceptor can break: it would accept a lower ballot after
/// telling a higher proposer it would not, and that proposer's choice rests on the promise.
#[cfg(feature = "consensus")]
pub(crate) fn encode_acceptor(state: &AcceptorSlot) -> Bytes {
    let mut v = Vec::with_capacity(ACCEPTOR_RECORD_LEN + 1);
    // `0x03` (row A) is `0x02` with one byte after the digest saying whether the acceptance is a
    // decision envelope; written only when it is, so a record for a legacy acceptance stays `0x02`.
    // `0x04` (P2 migration) is `0x03` with the envelope byte always present, then the electorate
    // groups the slot is tagged with (a count byte, then `u16` LE length + name each); written only
    // when there are any, so a record for a slot never claimed on an electorate group stays `0x02`/`0x03`.
    // `0x05` (CR30) is `0x04` with the group count allowed to be zero and, after the groups, where the
    // acceptance was made: `0x00` outside any electorate group, `0x01` then `u16` LE length + name on one.
    // Written only for an acceptance whose group is recorded ([`MadeIn`]), so every other record keeps its
    // older shape — and a release before 2.41.0 reads `0x05` as no record at all.
    let envelope = matches!(&state.accepted, Some((_, Accepted::Envelope(_))));
    let recorded = state.accepted.is_some() && state.made_in != MadeIn::Unknown;
    let tagged = !state.groups.is_empty() || recorded;
    v.push(if recorded { 0x05 } else if tagged { 0x04 } else if envelope { 0x03 } else { 0x02 });
    v.extend_from_slice(&state.promised.to_le_bytes());
    v.push(u8::from(state.promised_to.is_some()));
    v.extend_from_slice(&state.promised_to.unwrap_or(0).to_le_bytes());
    v.push(u8::from(state.accepted.is_some()));
    let (ab, d) = state.accepted.as_ref().map(|(b, a)| (*b, a.digest())).unwrap_or((0, [0u8; 32]));
    v.extend_from_slice(&ab.to_le_bytes());
    v.extend_from_slice(&d);
    if tagged {
        v.push(u8::from(envelope));
        let groups: Vec<&Arc<str>> = state.groups.iter().take(usize::from(u8::MAX)).collect();
        v.push(groups.len() as u8);
        for g in groups {
            let name = g.as_bytes();
            let len = name.len().min(usize::from(u16::MAX));
            v.extend_from_slice(&(len as u16).to_le_bytes());
            v.extend_from_slice(&name[..len]);
        }
        if recorded {
            match &state.made_in {
                MadeIn::Group(g) => {
                    v.push(1);
                    let name = g.as_bytes();
                    let len = name.len().min(usize::from(u16::MAX));
                    v.extend_from_slice(&(len as u16).to_le_bytes());
                    v.extend_from_slice(&name[..len]);
                }
                _ => v.push(0),
            }
        }
    } else if envelope {
        v.push(1);
    }
    // The value itself when it is small, so a restarted acceptor can still hand it to a proposer;
    // without it, a value known only by digest blocks every other proposal for the slot. Small,
    // because the record is gossiped cluster-wide and kept: a large value would be paid for on
    // every node, per acceptor, for good.
    if let Some((_, Accepted::Full(value) | Accepted::Envelope(value))) = &state.accepted
        && value.len() <= ACCEPTOR_RECORD_VALUE_CAP {
            v.extend_from_slice(value);
        }
    Bytes::from(v)
}

#[cfg(feature = "consensus")]
const ACCEPTOR_RECORD_LEN: usize = 1 + 8 + 1 + 8 + 1 + 8 + 32;

/// The largest accepted value the durable record carries; a larger one is recorded by digest only.
#[cfg(feature = "consensus")]
pub(crate) const ACCEPTOR_RECORD_VALUE_CAP: usize = 4096;

/// Decode a durable acceptor record in either shape: the current one ([`encode_acceptor`]) or the
/// 40-byte acceptance-only record written before 2.30.0, read as *promised at the accepted ballot,
/// to no named proposer* — which refuses a lower ballot and a different value at that ballot, the
/// most the old record can justify. Anything else is **no record**, never a partial one.
#[cfg(feature = "consensus")]
pub(crate) fn decode_acceptor(bytes: &[u8]) -> Option<AcceptorSlot> {
    if let Some((ballot, digest)) = decode_accepted(bytes) {
        return Some(AcceptorSlot {
            promised:    ballot,
            promised_to: None,
            accepted:    Some((ballot, Accepted::DigestOnly(digest))),
            groups:      Vec::new(),
            made_in:     MadeIn::Unknown,
        });
    }
    let (tagged, mut envelope, recorded) = match bytes.first() {
        Some(0x02) => (false, false, false), Some(0x03) => (false, true, false), Some(0x04) => (true, false, false),
        Some(0x05) => (true, false, true), _ => return None,
    };
    if bytes.len() < ACCEPTOR_RECORD_LEN { return None; }
    let u64_at = |i: usize| bytes[i..i + 8].try_into().ok().map(u64::from_le_bytes);
    let flag = |i: usize| match bytes.get(i)? { 0 => Some(false), 1 => Some(true), _ => None };
    // A tagged record: the envelope byte, the group count, then the groups; the value is what follows.
    let mut groups: Vec<Arc<str>> = Vec::new();
    let mut made_in = MadeIn::Unknown;
    let mut head = ACCEPTOR_RECORD_LEN + usize::from(envelope);
    if tagged {
        envelope = flag(ACCEPTOR_RECORD_LEN)?;
        let n = usize::from(*bytes.get(ACCEPTOR_RECORD_LEN + 1)?);
        if n == 0 && !recorded { return None; }
        let mut at = ACCEPTOR_RECORD_LEN + 2;
        for _ in 0..n {
            let len = usize::from(u16::from_le_bytes(bytes.get(at..at + 2)?.try_into().ok()?));
            let name = std::str::from_utf8(bytes.get(at + 2..at + 2 + len)?).ok()?;
            if !crate::agent::electorate::valid_group(name) { return None; }
            groups.push(Arc::from(name));
            at += 2 + len;
        }
        if groups.windows(2).any(|w| w[0] >= w[1]) { return None; }
        if recorded {
            made_in = match *bytes.get(at)? {
                0 => { at += 1; MadeIn::NoGroup }
                1 => {
                    let len = usize::from(u16::from_le_bytes(bytes.get(at + 1..at + 3)?.try_into().ok()?));
                    let name = std::str::from_utf8(bytes.get(at + 3..at + 3 + len)?).ok()?;
                    if !crate::agent::electorate::valid_group(name) { return None; }
                    at += 3 + len;
                    MadeIn::Group(Arc::from(name))
                }
                _ => return None,
            };
        }
        head = at;
    }
    let promised = u64_at(1)?;
    let promised_to = flag(9)?.then_some(u64_at(10)?);
    let accepted = if flag(18)? {
        let ab = u64_at(19)?;
        let mut d = [0u8; 32];
        d.copy_from_slice(&bytes[27..59]);
        if ab > promised { return None; }
        if bytes.len() < head || (envelope && !tagged && bytes[ACCEPTOR_RECORD_LEN] != 1) { return None; }
        let rest = &bytes[head..];
        if rest.is_empty() {
            Some((ab, Accepted::DigestOnly(d)))
        } else {
            let value = Bytes::copy_from_slice(rest);
            if value_digest(&value) != d { return None; }
            Some((ab, if envelope { Accepted::Envelope(value) } else { Accepted::Full(value) }))
        }
    } else {
        // `0x05` is written only beside an acceptance.
        if envelope || recorded || bytes.len() != head { return None; }
        None
    };
    Some(AcceptorSlot { promised, promised_to, accepted, groups, made_in })
}

/// **Recover this node's acceptor memory from its durable records.**
///
/// Called at startup **before any listener can vote**. Without it the acceptor's guarantee — *at
/// most one value per ballot* — would hold only for a process lifetime: a node that restarted
/// mid-ballot would forget what it accepted and could vote again, for a different value, at the
/// same ballot.
///
/// Recovered entries are [`Accepted::DigestOnly`]: enough to **refuse** a conflicting vote, which
/// is the safety property, and not enough to report a value in a promise, which is only a
/// liveness aid. Malformed records are skipped rather than guessed at.
#[cfg(feature = "consensus")]
pub(crate) fn prewarm_accepted(
    kv_state: &crate::store::KvState,
    node:     &NodeId,
    accepted: &AcceptorMemory,
) -> usize {
    let prefix = format!("{}{}/", mycelium_core::signal::kv_ns::CONSENSUS_ACCEPTED, node);
    let mut recovered = 0;
    let guard = kv_state.store.pin();
    for (key, entry) in guard.iter() {
        let Some(slot) = key.strip_prefix(prefix.as_str()) else { continue };
        let Some(bytes) = entry.data.as_ref() else { continue };
        let Some(state) = decode_acceptor(bytes) else { continue };
        accepted.pin().insert(Arc::from(slot), state);
        recovered += 1;
    }
    recovered
}

/// This node's acceptor memory, one entry per slot, shared by its acceptor and proposer roles.
#[cfg(feature = "consensus")]
pub(crate) type AcceptorMemory = papaya::HashMap<Arc<str>, AcceptorSlot>;

/// What a lock door hears of its own proposal (`TaskCtx::own_claim_watch`, #1116): `(slot, value digest)` → [`OwnClaim`].
#[cfg(feature = "consensus")]
pub(crate) type OwnClaims = papaya::HashMap<(Arc<str>, [u8; 32]), OwnClaim>;

#[cfg(feature = "consensus")]
#[derive(Clone, Copy, Debug, Default)]
pub(crate) struct OwnClaim {
    /// The token of the envelope this node's proposer claimed; `None` until it claims.
    token:     Option<u64>,
    /// Whether the proposal ran out of ballots because other proposers were ahead (#882).
    contended: bool,
    /// The digest of the value another member's acceptor said was decided instead.
    told:      Option<[u8; 32]>,
}

/// **A door's watch on its own proposal's claim** (#1116, review round 1 M1). Registered before the door proposes
/// `value` for `slot`; the proposer fills it in when **its own acceptor memory** accepts this node's own envelope of
/// that value (`note_own_claim`, at the claim in `propose_inner`), with that envelope's token. That is local evidence
/// no gossiped record and no other member's message can write: only this node's proposer claims, and only for the
/// envelope it built. Removed on drop, so an abandoned acquire leaves nothing.
#[cfg(feature = "consensus")]
pub(crate) struct OwnClaimWatch<'a> {
    claims: &'a OwnClaims,
    key:    (Arc<str>, [u8; 32]),
}

#[cfg(feature = "consensus")]
impl<'a> OwnClaimWatch<'a> {
    pub(crate) fn new(claims: &'a OwnClaims, slot: &str, value: &Bytes) -> Self {
        let key = (Arc::<str>::from(slot), value_digest(value));
        claims.pin().insert(key.clone(), OwnClaim::default());
        Self { claims, key }
    }

    /// The token of the envelope this node's own acceptor accepted for this proposal, if it got that far.
    pub(crate) fn claimed_token(&self) -> Option<u64> {
        self.claims.pin().get(&self.key).and_then(|c| c.token)
    }

    /// The digest of the value that another member's acceptor said was decided, if that ended this proposal.
    pub(crate) fn told(&self) -> Option<[u8; 32]> {
        self.claims.pin().get(&self.key).and_then(|c| c.told)
    }

    /// Whether this proposal's `Timeout` was contention: other proposers were ahead, so trying again is worth it. A
    /// `Timeout` for want of answers is not.
    pub(crate) fn contended(&self) -> bool {
        self.claims.pin().get(&self.key).is_some_and(|c| c.contended)
    }
}

#[cfg(feature = "consensus")]
impl Drop for OwnClaimWatch<'_> {
    fn drop(&mut self) { self.claims.pin().remove(&self.key); }
}

/// Fill in a door's [`OwnClaimWatch`] for `envelope`, which this node's proposer has just claimed in its own acceptor
/// memory: only an envelope of this node's own, and only for a watch a door registered (`update` changes nothing
/// absent — no entry is created here, so proposals no door watches cost one lookup).
#[cfg(feature = "consensus")]
fn note_own_claim(ctx: &TaskCtx, slot: &Arc<str>, envelope: &Bytes) {
    let Some(env) = crate::consensus_life::Envelope::decode(envelope) else { return };
    if env.proposer != ctx.node_id { return; }
    let token = env.token;
    ctx.own_claim_watch.pin().update((Arc::clone(slot), env.value_digest), move |c| OwnClaim { token: Some(token), ..*c });
}

/// Tell a door's [`OwnClaimWatch`] that its proposal, of `own`, ran out of ballots to other proposers.
#[cfg(feature = "consensus")]
fn note_contended(ctx: &TaskCtx, own: &crate::consensus_life::Envelope) {
    ctx.own_claim_watch.pin().update((Arc::from(own.slot.as_str()), own.value_digest), |c| OwnClaim { contended: true, ..*c });
}

/// Tell a door's [`OwnClaimWatch`] that its proposal, of `own`, ended because the value of digest `told` is decided.
#[cfg(feature = "consensus")]
fn note_told(ctx: &TaskCtx, own: &crate::consensus_life::Envelope, told: [u8; 32]) {
    ctx.own_claim_watch.pin().update((Arc::from(own.slot.as_str()), own.value_digest), |c| OwnClaim { told: Some(told), ..*c });
}

/// What this node's acceptor holds for one slot: the ballot it has **promised** not to go below,
/// whom it promised it to, and what it has **accepted**.
///
/// `promised` is never below the accepted ballot: accepting at a ballot is also promising it.
#[cfg(feature = "consensus")]
#[derive(Clone, Debug, Default)]
pub(crate) struct AcceptorSlot {
    /// The highest ballot promised or accepted; `0` for a fresh slot.
    pub(crate) promised:    u64,
    /// The proposer (`NodeId::id_hash`) `promised` was promised to. `None` for a record recovered
    /// from the pre-2.30.0 shape, which did not name one.
    pub(crate) promised_to: Option<u64>,
    /// The ballot and value most recently accepted.
    pub(crate) accepted:    Option<(u64, Accepted)>,
    /// The electorate groups a claim on this slot passed through the gate of (P2, migration step 2) — sorted,
    /// without duplicates, never removed: a retired member's manifest names every slot tagged with the retired
    /// group. Empty for a slot never claimed on an electorate group; in the durable record only when not.
    pub(crate) groups:      Vec<Arc<str>>,
    /// The group `accepted` was made in ([`MadeIn`]) — what a carry's phase 1 is filtered by. Meaningful only
    /// beside an acceptance.
    pub(crate) made_in:     MadeIn,
}

/// **Where an acceptance was made** (critique plan CR30). The acceptor memory is one record per slot whatever
/// group asks, so a member of two electorates — a predecessor and its successor — holds, for a carried slot,
/// either an acceptance made in the predecessor or one made in the successor, and until this was recorded
/// nothing told them apart: a carry's phase 1 adopted a predecessor acceptance the predecessor had outvoted.
#[cfg(feature = "consensus")]
#[derive(Clone, Debug, Default, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
pub(crate) enum MadeIn {
    /// Not known: accepted by a release before 2.41.0, or read back at a start from a record older than `0x05` —
    /// which is every record of a node that does not write the group (`consensus_record_acceptance_group` off).
    #[default]
    Unknown,
    /// Outside any electorate group — a cluster-scoped, cross-group or ungoverned group proposal.
    NoGroup,
    /// On this electorate group.
    Group(Arc<str>),
}

/// **What a carry ballot into electorate `group` hears of its promise quorum's acceptances** (critique plan CR30) —
/// pure, so it is tested on its own. `made_in[i]` is where `reports[i]` was made, the carrier's own among them;
/// `lineage` is `group` and the ancestors of it the carrier can name ([`ConsensusEngine::lineage`]).
///
/// - **Every reported acceptance was made in a group of the lineage:** the carry hears those made in `group` and no
///   other. That is the successor's own Paxos: an acceptance made in a predecessor is the predecessor's, counted in
///   its manifests, and the ballot numbers of two groups do not compare.
/// - **Any reported acceptance is of unknown group, was made outside every group, or names a group outside the
///   lineage:** the carry hears **all** of them, as it did before 2.41.0. Hearing only some would be worse than
///   hearing all: with a shared member's recorded copy of the predecessor's chosen value set aside and another
///   member's unrecorded, outvoted one heard, the carry adopts the outvoted value where the old rule carried the
///   chosen one (#787's review, F1). An acceptance made outside every group, or on an unrelated one — a
///   non-exclusive slot may be proposed on any electorate group — is treated the same way, since it can have
///   replaced one made in the successor on that member (the confirm round, G2). An ancestor's cannot, **as far as
///   it is checked**: a member answers a carry only once the direct predecessor's retirement is visible to it
///   (`carry_admissible`), which closes that predecessor there. For a grandparent or older the argument relies on
///   that group's own retirement record having reached the member by gossip — not checked at the carry. No rule
///   before this one is right in that state either, so it is a bound, not a regression.
///
/// So the result is never worse than the old rule, and is the sound one once every report is the lineage's.
#[cfg(feature = "consensus")]
pub(crate) fn carry_hears(reports: Vec<AcceptReport>, made_in: &[MadeIn], group: &str, lineage: &[Arc<str>]) -> Vec<AcceptReport> {
    let of_lineage = |m: &MadeIn| matches!(m, MadeIn::Group(g) if &**g == group || lineage.iter().any(|l| l == g));
    if reports.len() != made_in.len() || !made_in.iter().all(of_lineage) { return reports; }
    reports.into_iter().zip(made_in).filter(|(_, m)| matches!(m, MadeIn::Group(g) if &**g == group)).map(|(r, _)| r).collect()
}

/// The most groups [`ConsensusEngine::lineage`] names.
#[cfg(feature = "consensus")]
const LINEAGE_CAP: usize = 256;

/// Tags `slot`'s acceptor memory with `group` (retry-safe: a pure insert-if-absent).
#[cfg(feature = "consensus")]
pub(crate) fn tag_slot_group(memory: &AcceptorMemory, slot: &Arc<str>, group: &Arc<str>) {
    memory.pin().compute(Arc::clone(slot), |entry| {
        let cur = entry.map(|(_, s)| s.clone()).unwrap_or_default();
        if cur.groups.iter().any(|g| g == group) { return papaya::Operation::Abort(()); }
        let mut groups = cur.groups.clone();
        groups.push(Arc::clone(group));
        groups.sort();
        papaya::Operation::Insert(AcceptorSlot { groups, ..cur })
    });
}

/// Outcome of [`prepare_slot`].
#[cfg(feature = "consensus")]
#[derive(Clone, Debug)]
pub(crate) enum PrepareOutcome {
    /// The promise is recorded; carries what this acceptor had accepted.
    Promised(Option<(u64, Accepted)>),
    /// Refused: this acceptor has promised `promised` (to another proposer, when equal).
    Refused { promised: u64, accepted: Option<(u64, Accepted)> },
}

/// **Promise `ballot` to `proposer`, or refuse.** A ballot at or below `floor` — the slot's decided
/// ballot ([`consensus_ns::DECIDED`]) — belongs to a finished decision and is always refused.
/// Otherwise granted for a ballot above anything promised, and
/// for a re-sent prepare at the ballot already promised **to the same proposer**; refused for a
/// lower ballot or for a second proposer at an equal one — which is what keeps a ballot to one
/// proposer, and so to one value, when ballots are drawn from a shared key.
///
/// The `compute` closure re-reads the entry on every attempt and is retry-safe.
#[cfg(feature = "consensus")]
#[allow(dead_code)] // the engine promises through `prepare_slot_tagged`; the tests, the model and the rule's documentation use this one
pub(crate) fn prepare_slot(
    memory:   &AcceptorMemory,
    slot:     &Arc<str>,
    ballot:   u64,
    proposer: u64,
    floor:    u64,
) -> PrepareOutcome {
    prepare_slot_tagged(memory, slot, ballot, proposer, floor).0
}

/// [`prepare_slot`], with where the acceptance it reports was made ([`MadeIn`]) — read in the same `compute` as the
/// promise, so the two describe one state (CR30).
#[cfg(feature = "consensus")]
pub(crate) fn prepare_slot_tagged(
    memory:   &AcceptorMemory,
    slot:     &Arc<str>,
    ballot:   u64,
    proposer: u64,
    floor:    u64,
) -> (PrepareOutcome, MadeIn) {
    use papaya::Operation;
    let mut outcome = PrepareOutcome::Refused { promised: 0, accepted: None };
    let mut made_in = MadeIn::Unknown;
    memory.pin().compute(Arc::clone(slot), |entry| {
        let cur = entry.map(|(_, s)| s.clone()).unwrap_or_default();
        let reported = cur.accepted.clone();
        made_in = cur.made_in.clone();
        if ballot <= floor {
            outcome = PrepareOutcome::Refused { promised: cur.promised.max(floor), accepted: reported };
            return Operation::Abort(());
        }
        let granted = ballot > cur.promised
            || (ballot == cur.promised && cur.promised_to == Some(proposer));
        if granted {
            outcome = PrepareOutcome::Promised(reported);
            Operation::Insert(AcceptorSlot { promised: ballot, promised_to: Some(proposer), ..cur })
        } else {
            outcome = PrepareOutcome::Refused { promised: cur.promised, accepted: reported };
            Operation::Abort(())
        }
    });
    (outcome, made_in)
}

/// One acceptor's report in a promise quorum: `(accepted_ballot, digest, value if known)`.
#[cfg(feature = "consensus")]
pub(crate) type AcceptReport = (u64, [u8; 32], Option<Bytes>);

/// Where a successor's predecessor stands on this node (`ConsensusEngine::predecessor_state`).
#[derive(Clone, Debug, PartialEq, Eq)]
enum PredecessorState {
    /// Its retirement to the successor is not visible here, and it is not dropped.
    Waiting,
    /// Retired to the successor; the carry is not complete here.
    Retired,
    /// The successor's completion of its carry is visible here (which stands as proof of the retirement).
    Complete,
    /// Retired to another successor, and not dropped by this one.
    Elsewhere(String),
    /// Dropped by the successor (and not retired to it).
    Dropped,
}

/// What a proposer may propose after a promise quorum answered — [`choose_after_prepare`].
#[cfg(feature = "consensus")]
#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) enum Phase1Choice {
    /// No acceptor in the quorum had accepted anything: any value is safe, so keep the current one.
    Keep,
    /// Carry this value, accepted at this ballot — the highest any promiser reported.
    Adopt(u64, Bytes),
    /// The highest acceptance is known only by digest (its acceptors restarted), and it is not the
    /// current value: proposing anything would risk overwriting a chosen value, so do not.
    Blocked,
}

/// **The phase-1 rule.** Among the acceptances reported by acceptors that promised this ballot,
/// the one at the highest ballot decides: carry it. Classic Paxos, stated over digests so an
/// acceptor that restarted — and holds only the digest — still constrains the proposer.
///
/// Note what is *not* consulted: a value adopted earlier from a refusal. A value accepted outside
/// the promise quorum at a higher ballot was not chosen, and preferring it over the quorum's
/// highest could overwrite one that was.
#[cfg(feature = "consensus")]
pub(crate) fn choose_after_prepare(current: &Bytes, reports: &[AcceptReport]) -> Phase1Choice {
    let Some(top) = reports.iter().filter(|r| r.0 > 0).map(|r| r.0).max() else {
        return Phase1Choice::Keep;
    };
    let at_top = || reports.iter().filter(move |r| r.0 == top);
    // One value per ballot is what the rule rests on; two digests at one ballot means it did not
    // hold (a pre-2.30.0 proposer), and either choice could overwrite the chosen one.
    let first = at_top().next().map(|r| r.1);
    if at_top().any(|r| Some(r.1) != first) { return Phase1Choice::Blocked; }
    if let Some(v) = at_top().find_map(|r| r.2.clone().filter(|v| value_digest(v) == r.1)) {
        return Phase1Choice::Adopt(top, v);
    }
    let mine = value_digest(current);
    if at_top().all(|r| r.1 == mine) { Phase1Choice::Keep } else { Phase1Choice::Blocked }
}

/// What this node accepted at a ballot.
///
/// Two shapes, because two requirements pull apart. A promise must report the **value** so a
/// proposer at a higher ballot can adopt it, which needs the bytes. Surviving a restart needs a
/// record small enough to write on the voting path, which wants a digest. So the live entry keeps
/// the value, and the durable record keeps the digest — and a node that has restarted holds
/// [`DigestOnly`](Self::DigestOnly): still able to **refuse** a conflicting vote, which is the
/// safety property, but unable to help a proposer adopt, which is only liveness.
#[cfg(feature = "consensus")]
#[derive(Clone, Debug)]
pub(crate) enum Accepted {
    /// Accepted in this process: the value is known and can be reported in a promise.
    Full(Bytes),
    /// Recovered from the durable record after a restart: the digest is known, the value is not.
    DigestOnly([u8; 32]),
    /// A decision envelope (`consensus_life::Envelope`, row A) accepted from a `ProposeTerm`: the
    /// value Paxos decided is the envelope, so reporting it carries the decision's window, lineage,
    /// proposer and token to an adopter.
    Envelope(Bytes),
}

#[cfg(feature = "consensus")]
impl Accepted {
    /// The digest of whatever was accepted — the only thing equality is ever asked about.
    pub(crate) fn digest(&self) -> [u8; 32] {
        match self {
            Accepted::Full(v) | Accepted::Envelope(v) => value_digest(v),
            Accepted::DigestOnly(d) => *d,
        }
    }
    /// The value, when this node still has it. `None` after a restart.
    pub(crate) fn value(&self) -> Option<Bytes> {
        match self {
            Accepted::Full(v) | Accepted::Envelope(v) => Some(v.clone()),
            Accepted::DigestOnly(_) => None,
        }
    }
}

/// **Claim this node's single vote at `ballot` for `value`, or refuse.**
///
/// The one place both of this node's roles pass through. A node is an acceptor when it answers
/// someone else's proposal, and *also* an acceptor when it proposes — proposing a value **is**
/// accepting it — so both must consult and update the same memory, or the node equivocates with
/// itself: accept `v_X` at ballot 1 as a voter, self-vote `v_Y` at ballot 1 as a proposer, and two
/// proposers can each reach quorum with a different value at one ballot.
///
/// Returns `true` when the claim is recorded and the caller may vote. The `compute` closure is a
/// compare-and-set and therefore **retry-safe**: it re-reads the current entry on every attempt and
/// never acts on a value captured outside the closure.
///
/// Since 2.30.0 the claim also honours the **promise**: a ballot below the one promised is refused,
/// and at the promised ballot only the proposer it was promised to may claim — see
/// [`ConsensusMsg::PrepareTerm`]. A ballot at or below `floor`, the slot's decided ballot, is refused.
///
/// The memory is **not erased on commit**. It used to be, to bound the record prefix, and that
/// dropped promises: a delayed lower-ballot proposal reached acceptors that had forgotten what they
/// promised and could commit a second value (2026-10-08 review). Since row A (2.32.0) it is
/// **collected once its decision is over** — released, or its lease lapsed — and only when it
/// promises nothing above that decision's ballot, after the decided floor has been raised to it on
/// stable storage ([`ConsensusEngine::collect_finished`]). A permanent decision's memory is kept.
#[cfg(feature = "consensus")]
#[cfg_attr(not(test), allow(dead_code))] // the engine claims through the `_in`/`_for` form; tests and the rule's documentation use this one
pub(crate) fn claim_vote(
    memory:   &AcceptorMemory,
    slot:     &Arc<str>,
    ballot:   u64,
    value:    &Bytes,
    proposer: u64,
    floor:    u64,
) -> bool {
    claim(memory, slot, ballot, Accepted::Full(value.clone()), proposer, floor, MadeIn::Unknown)
}

/// [`claim_vote`] for a decision envelope (row A): the same rule, recorded as
/// [`Accepted::Envelope`] so it is reported flagged.
#[cfg(feature = "consensus")]
#[allow(dead_code)] // the engine claims through `claim_envelope_in`; the tests of one feature set use this one
pub(crate) fn claim_envelope(
    memory:   &AcceptorMemory,
    slot:     &Arc<str>,
    ballot:   u64,
    envelope: &Bytes,
    proposer: u64,
    floor:    u64,
) -> bool {
    claim(memory, slot, ballot, Accepted::Envelope(envelope.clone()), proposer, floor, MadeIn::Unknown)
}

/// [`claim_envelope`], recording where the acceptance is made ([`ConsensusEngine::made_in`]).
#[cfg(feature = "consensus")]
pub(crate) fn claim_envelope_in(
    memory: &AcceptorMemory, slot: &Arc<str>, ballot: u64, envelope: &Bytes, proposer: u64, floor: u64, made_in: MadeIn,
) -> bool {
    claim(memory, slot, ballot, Accepted::Envelope(envelope.clone()), proposer, floor, made_in)
}

#[cfg(feature = "consensus")]
fn claim(
    memory:   &AcceptorMemory,
    slot:     &Arc<str>,
    ballot:   u64,
    accept:   Accepted,
    proposer: u64,
    floor:    u64,
    made_in:  MadeIn,
) -> bool {
    use papaya::Operation;
    let want = accept.digest();
    let mut granted = false;
    memory.pin().compute(Arc::clone(slot), |entry| {
        // Recomputed from scratch on every retry — never from a prior attempt's result.
        let cur = entry.map(|(_, s)| s.clone()).unwrap_or_default();
        granted = ballot > floor && may_accept(&cur, ballot, want, proposer);
        if granted {
            Operation::Insert(AcceptorSlot {
                promised:    ballot,
                promised_to: Some(proposer),
                accepted:    Some((ballot, accept.clone())),
                groups:      cur.groups.clone(),
                made_in:     made_in.clone(),
            })
        } else {
            Operation::Abort(())
        }
    });
    granted
}

/// The accept rule over a slot's state: above the promise, always; below it, never; at it, only
/// for the proposer it was promised to (or no named one — a pre-2.30.0 record) **and** only for the
/// value already accepted there, if any. Comparison is by digest, so a value recovered from the
/// durable record after a restart is as decisive as one accepted in this process.
#[cfg(feature = "consensus")]
fn may_accept(cur: &AcceptorSlot, ballot: u64, digest: [u8; 32], proposer: u64) -> bool {
    use std::cmp::Ordering::*;
    match ballot.cmp(&cur.promised) {
        Less    => false,
        Greater => true,
        Equal   => {
            let same_proposer = cur.promised_to.is_none_or(|p| p == proposer);
            let prior = cur.accepted.as_ref().filter(|(b, _)| *b == ballot).map(|(_, a)| a.digest());
            same_proposer && may_cast_vote_digest(ballot, prior, ballot, digest)
        }
    }
}

/// `may_cast_vote` over digests — the form both roles and the restart path share.
#[cfg(feature = "consensus")]
fn may_cast_vote_digest(
    local_ballot: u64,
    prior:        Option<[u8; 32]>,
    ballot:       u64,
    digest:       [u8; 32],
) -> bool {
    use std::cmp::Ordering::*;
    match ballot.cmp(&local_ballot) {
        Less    => false,
        Greater => true,
        Equal   => prior.is_none_or(|p| p == digest),
    }
}
pub(crate) fn encode_ballot(ballot: u64) -> Bytes {
    Bytes::copy_from_slice(&ballot.to_le_bytes())
}

pub(crate) fn decode_ballot(bytes: &Bytes) -> u64 {
    if bytes.len() >= 8 {
        u64::from_le_bytes(bytes[..8].try_into().unwrap_or([0u8; 8]))
    } else {
        0
    }
}

/// Wrapper used when `tls` is enabled: the raw `ConsensusMsg` bytes, the node that signed them, and its signature in the
/// signing envelope (`docs/reference/signatures.md`), of the domain `consensus/message` in the signer's fleet.
/// Encoded with `serde_fixint`, as `ConsensusMsg` itself is.
///
/// The TLS transport already prevents unauthenticated TCP connections; this adds a second layer that
/// authenticates the *origin* of each consensus message and binds a vote or a proposal to the signer's
/// identity (`signer_authorized`) — so a node cannot impersonate another when voting, and a ballot with a bad or
/// unknown signature, or one made in another fleet, is dropped. It is **not** full Byzantine
/// tolerance: it does not require a quorum certificate on a commit, so a compromised insider can
/// still emit other malformed protocol messages. Mycelium is CFT, not BFT; this raises the bar against impersonation, it
/// does not make consensus BFT. **Nor does it stop a replay inside the fleet:** the signed bytes name no scope and no
/// time, so a member can send a genuine message again, or at another scope.
#[cfg(feature = "tls")]
#[derive(serde::Serialize, serde::Deserialize)]
pub(crate) struct SignedConsensusMsg {
    pub msg_bytes: Bytes,
    pub signer:    NodeId,
    pub signature: mycelium_core::sig::Signature,
}

/// Answers this node's acceptor **withheld** because its record did not reach the WAL — a prepare
/// not acked, a proposal not voted (`persist_acceptor`). Beside the proposer's own
/// `mycelium_consensus_timeouts_total{reason="unrecorded"}`; both also count on
/// `mycelium_consensus_unrecorded_total{role}`. Non-zero means this node's disk is refusing the
/// fsync a promise needs, and it is silently absent from every round it is asked into.
#[cfg(feature = "consensus")]
static ACCEPTOR_ANSWERS_UNRECORDED: std::sync::atomic::AtomicU64 = std::sync::atomic::AtomicU64::new(0);

/// How many answers this node's acceptor withheld because its record did not reach the WAL.
#[cfg(feature = "consensus")]
#[cfg_attr(not(feature = "gateway"), allow(dead_code))] // read by the gateway's stats route
pub(crate) fn acceptor_answers_unrecorded() -> u64 {
    ACCEPTOR_ANSWERS_UNRECORDED.load(std::sync::atomic::Ordering::Relaxed)
}

/// **Consensus messages this node's engine received and did not act on** (`TaskCtx::consensus_refused`; `/stats`
/// `consensus_messages_refused`). Detection only: each was dropped before and still is. Beside it, a consensus kind's
/// `handler_full` (`consensus_signal_drops`) is not always a loss to a ballot: the full channel can be a subscriber
/// the message was not for — another proposal's `vote_rx`, a carry's `page_rx`, or an SSE tap.
#[derive(Default)]
pub(crate) struct ConsensusRefused {
    /// Payloads that did not decode, or — under `[tls]` — whose signature did not verify against the signer's
    /// trusted keys, or whose signer is not the voter or proposer it names (`decode_verify`). Counts **distinct
    /// nonces** (`note_unverified`): the nonce is the sender's choice, so a reused nonce — a peer repeating it after the
    /// transport seen-set's TTL — is counted once until the set clears. Every such message is still dropped; it is
    /// only undercounted.
    pub(crate) unverified: std::sync::atomic::AtomicU64,
    /// Prepares and proposals the acceptor skipped while this node read itself opaque (`abstain_when_opaque`).
    pub(crate) abstained: std::sync::atomic::AtomicU64,
    /// Nonces of the messages counted in `unverified`, so a message decoded by several receivers here — the listener,
    /// and each proposal in flight (its `vote_rx`, `nack_rx`, a carry's `page_rx`) — counts once. Bounded: past
    /// [`REFUSED_NONCES_MAX`] it is cleared, after which a message still being decoded could count again.
    counted: papaya::HashSet<u64>,
}

impl std::fmt::Debug for ConsensusRefused {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        use std::sync::atomic::Ordering::Relaxed;
        f.debug_struct("ConsensusRefused")
            .field("unverified", &self.unverified.load(Relaxed)).field("abstained", &self.abstained.load(Relaxed)).finish()
    }
}

/// The bound on [`ConsensusRefused`]'s remembered nonces.
const REFUSED_NONCES_MAX: usize = 4096;

impl ConsensusRefused {
    /// Counts the received message `nonce` as unverified, once. Keyed on the sender-chosen nonce, so `unverified`
    /// counts distinct nonces: a forgery repeated under a reused nonce (after the transport seen-set has expired it)
    /// is dropped every time but counted once, until the set clears at [`REFUSED_NONCES_MAX`].
    pub(crate) fn note_unverified(&self, nonce: u64) {
        let seen = self.counted.pin();
        if seen.len() >= REFUSED_NONCES_MAX {
            seen.clear();
        }
        if seen.insert(nonce) {
            self.unverified.fetch_add(1, std::sync::atomic::Ordering::Relaxed);
        }
    }

    /// The `/stats` object: `{"unverified": n, "abstained": n}`.
    #[cfg_attr(not(feature = "gateway"), allow(dead_code))] // read by the gateway's stats route
    pub(crate) fn to_json(&self) -> serde_json::Value {
        use std::sync::atomic::Ordering::Relaxed;
        serde_json::json!({ "unverified": self.unverified.load(Relaxed), "abstained": self.abstained.load(Relaxed) })
    }
}

// ── Voter task ───────────────────────────────────────────────────────────────

/// Test hook, per voter node: votes on a plain group's proposal go `Individual` to the proposer, as before the
/// maintainer's decision of 2026-12-16 (`ConsensusEngine::phase2_vote_scope`). For tests and measurements of the
/// `Individual` address itself on a plain group (#874 PR 1/2's tests, §8.10's roster control), not a shipped path.
#[cfg(test)]
pub(crate) static TEST_VOTES_TO_PROPOSER_ON_PLAIN_GROUPS: std::sync::LazyLock<papaya::HashSet<String>> =
    std::sync::LazyLock::new(papaya::HashSet::new);

/// Test hook, per voter node: its votes go at the proposal's own scope (`ConsensusEngine::phase2_vote_scope`). For a
/// `Group` proposal that is a voter that has not adopted the electorate yet; for a `Cluster` one it is the measurement's
/// comparison arm (§8.10), which no shipped node runs. Its electorate gate and routes are unchanged.
#[cfg(test)]
pub(crate) static TEST_VOTES_AT_PROPOSAL_SCOPE: std::sync::LazyLock<papaya::HashSet<String>> =
    std::sync::LazyLock::new(papaya::HashSet::new);

/// Test hook, per voter node: the cap its electorate route set is held to in place of `k` — `2` for §8.6's Cap cell,
/// `0` for the measurement's arm with no routes (every warm `Refused`, no writer spawned, no `Ping`).
#[cfg(test)]
pub(crate) static TEST_ROUTE_CAP: std::sync::LazyLock<papaya::HashMap<String, usize>> =
    std::sync::LazyLock::new(papaya::HashMap::new);

/// Test hook, per acceptor node: a slot prefix and how many of its prepares still go unanswered — a promise lost, so
/// the proposer's prepare phase waits out its timeout and the next ballot decides.
#[cfg(test)]
pub(crate) static TEST_SWALLOW_PREPARES: std::sync::LazyLock<
    papaya::HashMap<String, (String, Arc<std::sync::atomic::AtomicU32>)>,
> = std::sync::LazyLock::new(papaya::HashMap::new);

#[cfg(test)]
fn test_swallow_prepare(node: &NodeId, slot: &str) -> bool {
    use std::sync::atomic::Ordering;
    let hook = TEST_SWALLOW_PREPARES.pin().get(&node.to_string()).cloned();
    hook.is_some_and(|(prefix, left)| {
        slot.starts_with(prefix.as_str()) && left.fetch_update(Ordering::SeqCst, Ordering::SeqCst, |n| n.checked_sub(1)).is_ok()
    })
}

/// Test hook, per proposer node: a slot prefix and how many of its own claims are still refused without being made —
/// as when this node promised a higher ballot between its phase 1 and its claim — so the proposal moves to its next
/// ballot holding whatever phase 1 chose and having accepted nothing.
#[cfg(test)]
pub(crate) static TEST_REFUSE_OWN_CLAIMS: std::sync::LazyLock<
    papaya::HashMap<String, (String, Arc<std::sync::atomic::AtomicU32>)>,
> = std::sync::LazyLock::new(papaya::HashMap::new);

#[cfg(test)]
fn test_refuse_own_claim(node: &NodeId, slot: &str) -> bool {
    use std::sync::atomic::Ordering;
    let hook = TEST_REFUSE_OWN_CLAIMS.pin().get(&node.to_string()).cloned();
    hook.is_some_and(|(prefix, left)| {
        slot.starts_with(prefix.as_str()) && left.fetch_update(Ordering::SeqCst, Ordering::SeqCst, |n| n.checked_sub(1)).is_ok()
    })
}

/// Test hook, per node: a slot prefix whose proposals this node's listener holds, unanswered, until the hold is
/// released — as when the listener runs late while remote votes decide the slot — so it answers them only after its
/// node has decided (#951; `consensus_vote_cost_tests`, `consensus_votes_to_proposer_tests`). Installed through
/// [`hold_proposals`], whose guard removes and releases it on drop.
#[cfg(test)]
static TEST_HOLD_PROPOSALS: std::sync::LazyLock<papaya::HashMap<String, Arc<ProposalHold>>> =
    std::sync::LazyLock::new(papaya::HashMap::new);

/// **Test-only:** one node's hold on the proposals for a slot prefix ([`hold_proposals`]).
#[cfg(test)]
pub(crate) struct ProposalHold {
    prefix:   String,
    released: tokio::sync::watch::Sender<bool>,
    /// How many proposals have reached the hold.
    reached:  std::sync::atomic::AtomicU64,
}

/// **Test-only:** removes the node's hold and releases every proposal waiting in it, on drop — a test that panics
/// first leaves no listener held.
#[cfg(test)]
pub(crate) struct ProposalHoldGuard {
    node: String,
    hold: Arc<ProposalHold>,
}

#[cfg(test)]
impl ProposalHoldGuard {
    /// How many proposals have reached the hold so far.
    pub(crate) fn reached(&self) -> u64 {
        self.hold.reached.load(std::sync::atomic::Ordering::SeqCst)
    }
}

#[cfg(test)]
impl Drop for ProposalHoldGuard {
    fn drop(&mut self) {
        let pinned = TEST_HOLD_PROPOSALS.pin();
        if pinned.get(&self.node).is_some_and(|h| Arc::ptr_eq(h, &self.hold)) {
            pinned.remove(&self.node);
        }
        self.hold.released.send_replace(true);
    }
}

/// **Test-only:** holds `node`'s listener on every proposal for a slot starting with `prefix`, before its claim,
/// until the returned guard is dropped.
#[cfg(test)]
pub(crate) fn hold_proposals(node: &NodeId, prefix: &str) -> ProposalHoldGuard {
    let hold = Arc::new(ProposalHold {
        prefix:   prefix.to_string(),
        released: tokio::sync::watch::channel(false).0,
        reached:  std::sync::atomic::AtomicU64::new(0),
    });
    TEST_HOLD_PROPOSALS.pin().insert(node.to_string(), Arc::clone(&hold));
    ProposalHoldGuard { node: node.to_string(), hold }
}

#[cfg(test)]
async fn test_hold_proposal(node: &NodeId, slot: &str) {
    let hook = TEST_HOLD_PROPOSALS.pin().get(&node.to_string()).cloned();
    if let Some(hold) = hook && slot.starts_with(hold.prefix.as_str()) {
        hold.reached.fetch_add(1, std::sync::atomic::Ordering::SeqCst);
        let mut rx = hold.released.subscribe();
        let _ = rx.wait_for(|v| *v).await;
    }
}

/// Answers a phase 1 ([`PrepareTerm`](ConsensusMsg::PrepareTerm) and its electorate forms): promise and report, or refuse and say what was
/// promised. The promise is **on stable storage before the answer leaves** — applied to the store,
/// then handed to the WAL and fsynced (`persist_acceptor`), the same rung a vote's record and a
/// commit reach — because a proposer chooses its value on the strength of it, and a restart must
/// not let this node break it. Until 2.32.0 this said "handed to the WAL" and was not: the record
/// was applied and gossiped only. A promise that does not reach the WAL is **not answered**, and
/// the withheld answer is counted (`acceptor_answers_unrecorded`).
#[cfg(feature = "consensus")]
async fn answer_prepare(
    ctx: &ConsensusEngine, slot: Arc<str>, ballot: u64, (proposer, process): (NodeId, u64), gate: Option<Gate>, tagged: bool,
) {
    // A slot whose forgotten promise was detected is not answered until the next start (`acceptor_guard`).
    if crate::agent::acceptor_guard::withheld(&ctx.task_ctx, &slot) { return; }
    #[cfg(test)]
    if test_swallow_prepare(&ctx.task_ctx.node_id, &slot) { return; }
    let floor = ctx.floor(&slot);
    // P2: the promise passes the electorate's gate, which only decides. A gate that refused sends no promise
    // (round 3, finding 5).
    // The acceptance is reported as it is held, with where it was made, read in the promise's own `compute`; a
    // carrier that asked (`tagged`, CR30) is told, and decides what to hear over its whole quorum.
    let outcome = ctx.claim_gated(gate.as_ref(), || prepare_slot_tagged(&ctx.task_ctx.consensus_accepted, &slot, ballot, proposer.id_hash(), floor));
    let Some((outcome, made_in)) = outcome else {
        if let Some(g) = &gate {
            let digest = crate::agent::electorate::cached(&ctx.task_ctx, &g.group).map_or([0; 32], |d| d.digest());
            refuse_stale(ctx, slot, proposer, (g.epoch + 1, digest));
        }
        return;
    };
    match outcome {
        PrepareOutcome::Promised(acc) => {
            if !ctx.persist_acceptor(&slot).await {
                note_answer_unrecorded(&slot, ballot, "not answering the prepare");
                return;
            }
            let accepted_ballot = acc.as_ref().map(|(b, _)| *b).unwrap_or(0);
            let accepted_digest = acc.as_ref().map(|(_, a)| a.digest());
            let committed_digest = ctx.live_digest(&slot);
            let ack = if tagged {
                ConsensusMsg::PrepareAckTagged {
                    slot: Arc::clone(&slot), ballot, voter: ctx.task_ctx.node_id.clone(),
                    accepted_ballot, accepted_digest,
                    accepted_is_envelope: matches!(acc, Some((_, Accepted::Envelope(_)))),
                    accepted: acc.and_then(|(_, a)| a.value()),
                    committed_digest, made_in, asked_by: process,
                }
            } else {
                ConsensusMsg::PrepareAckTerm {
                    slot: Arc::clone(&slot), ballot, voter: ctx.task_ctx.node_id.clone(),
                    accepted_ballot, accepted_digest,
                    accepted_is_envelope: matches!(acc, Some((_, Accepted::Envelope(_)))),
                    accepted: acc.and_then(|(_, a)| a.value()),
                    committed_digest, asked_by: process, at_ms: mycelium_core::sim_seam::wall_now_ms(),
                }
            };
            ctx.answer(consensus_kind::VOTE, proposer, process, ctx.sign_payload(encode_consensus_msg(&ack)));
        }
        PrepareOutcome::Refused { promised, accepted } => {
            emit_refusal(ctx, &slot, promised, accepted, proposer, false);
        }
    }
}

/// A refusal reporting what this acceptor holds, as a [`PromiseTerm`](ConsensusMsg::PromiseTerm) — and, refusing a
/// *proposal*, a [`Nack`](ConsensusMsg::Nack) beside it.
#[cfg(feature = "consensus")]
fn emit_refusal(
    ctx: &ConsensusEngine, slot: &Arc<str>, seen: u64, held: Option<(u64, Accepted)>, proposer: NodeId, with_nack: bool,
) {
    let refusal = ConsensusMsg::PromiseTerm {
        slot: Arc::clone(slot), seen_ballot: seen,
        accepted_ballot: held.as_ref().map(|(b, _)| *b).unwrap_or(0),
        accepted_is_envelope: matches!(held, Some((_, Accepted::Envelope(_)))),
        accepted: held.and_then(|(_, a)| a.value()),
    };
    ctx.emit(
        Arc::from(consensus_kind::NACK),
        SignalScope::Individual(proposer.clone()),
        ctx.sign_payload(encode_consensus_msg(&refusal)),
    );
    if !with_nack { return; }
    let nack = ConsensusMsg::Nack { slot: Arc::clone(slot), seen_ballot: seen };
    ctx.emit(
        Arc::from(consensus_kind::NACK),
        SignalScope::Individual(proposer),
        ctx.sign_payload(encode_consensus_msg(&nack)),
    );
}

/// The caller's value an acceptance holds — an envelope's value, a legacy value as it is; `None` when only the
/// digest survived a restart.
#[cfg(feature = "consensus")]
fn raw_accepted(a: &Accepted) -> Option<Bytes> {
    match a {
        Accepted::Envelope(e) => raw_of(e),
        Accepted::Full(v) => Some(v.clone()),
        Accepted::DigestOnly(_) => None,
    }
}

/// Refuses a proposal whose electorate is not this node's own, naming the electorate it holds (P2).
#[cfg(feature = "consensus")]
fn refuse_stale(ctx: &ConsensusEngine, slot: Arc<str>, proposer: NodeId, own: (u64, [u8; 32])) {
    #[cfg(feature = "metrics")]
    metrics::counter!("mycelium_electorate_stale_refusals_total").increment(1);
    tracing::debug!(slot = %slot, proposer = %proposer, epoch = own.0, "consensus: refusing a proposal for another electorate");
    let refusal = ConsensusMsg::StaleElectorate {
        slot, voter: ctx.task_ctx.node_id.clone(), epoch: own.0, electorate: own.1,
    };
    ctx.emit(
        Arc::from(consensus_kind::NACK),
        SignalScope::Individual(proposer),
        ctx.sign_payload(encode_consensus_msg(&refusal)),
    );
}

/// A retired group's member answering a successor's [`CarryManifestRequest`](ConsensusMsg::CarryManifestRequest)
/// (migration step 2; design record §8.3): only a member of the retired `group`, only when `group`'s retirement to
/// `successor` verifies here and `proposer` is a member of `successor`. The member closes the group for good and
/// puts the retirement on stable storage first (`close_for_carry`), then reports one page of its acceptor memory
/// for the group — read after the close, so an ordinary acceptance in flight is either in the manifest or refused.
#[cfg(feature = "consensus")]
async fn answer_manifest(
    ctx: &ConsensusEngine, group: Arc<str>, successor: Arc<str>, proposer: NodeId, after: Option<Arc<str>>, nonce: u64,
) {
    let me = &ctx.task_ctx.node_id;
    let Some(d) = ctx.electorate_view(&group) else { return };
    if !d.contains(me) { return; }
    if ctx.retirement_view(&group).is_none_or(|r| r.successor != *successor) { return; }
    let Some(s) = ctx.electorate_view(&successor) else { return };
    if !s.contains(&proposer) || !s.predecessors.contains(&*group) { return; }
    if !ctx.close_for_carry(&d).await {
        note_answer_unrecorded(&group, 0, "not reporting a manifest to the successor");
        return;
    }
    let (entries, done) = ctx.manifest_entries(&group, after.as_deref(), MANIFEST_PAGE_ENTRIES, MANIFEST_PAGE_BYTES);
    let page = ConsensusMsg::CarryManifestPage { group, successor, voter: me.clone(), after, nonce, entries, done };
    ctx.emit(
        Arc::from(consensus_kind::VOTE),
        SignalScope::Individual(proposer),
        ctx.sign_payload(encode_consensus_msg(&page)),
    );
}

/// An acceptor's record did not reach the WAL, so its answer is withheld: counted and warned.
#[cfg(feature = "consensus")]
fn note_answer_unrecorded(slot: &str, ballot: u64, what: &str) {
    ACCEPTOR_ANSWERS_UNRECORDED.fetch_add(1, std::sync::atomic::Ordering::Relaxed);
    #[cfg(feature = "metrics")]
    metrics::counter!("mycelium_consensus_unrecorded_total", "role" => "acceptor").increment(1);
    tracing::warn!(slot = %slot, ballot, "consensus: acceptor record not on stable storage; {what}");
}

/// **The acceptor collector** (row A, C2): every [`ACCEPTOR_COLLECT_INTERVAL_MS`], through the timer
/// seam, collects up to [`ACCEPTOR_COLLECT_BUDGET`] slots whose decision is over
/// ([`ConsensusEngine::collect_finished`]). A task of its own, started beside the listener and stopped
/// with it, so its fsyncs never delay a vote (the adversarial review of #600, finding 4). It runs
/// concurrently with the listener's and the proposer's acceptor writes; `acceptor_records` and the
/// removal's compare-and-set serialise them.
#[cfg(feature = "consensus")]
pub(crate) async fn run_acceptor_collector(
    ctx:             ConsensusEngine,
    mut cancel:      oneshot::Receiver<()>,
    mut shutdown_rx: watch::Receiver<bool>,
) {
    let mut collect = mycelium_core::sim_seam::interval_ms(
        "consensus/collect", ACCEPTOR_COLLECT_INTERVAL_MS, time::MissedTickBehavior::Skip,
    );
    // The interval's first tick is immediate; the first pass runs one interval after the listener
    // starts, so a just-started node is not collecting while it is still catching up.
    collect.tick().await;
    // #1133: every split gauge exists at 0 before the first split, so an alert on its `delta` sees the first one.
    ctx.task_ctx.split_decisions.publish_metrics();
    loop {
        tokio::select! { biased;
            _ = &mut cancel => break,
            _ = async { let _ = shutdown_rx.wait_for(|v| *v).await; } => break,
            _ = collect.tick() => {
                let _ = ctx.collect_finished().await;
                // #1133 step 1: pending splits resolve or confirm before the records under them are collected.
                ctx.task_ctx.split_decisions.sweep(&ctx.task_ctx, mycelium_core::sim_seam::wall_now_ms());
                let _ = ctx.collect_records().await;
            }
        }
    }
}

/// Background voter task — processes incoming consensus signals and emits
/// votes, nacks, and KV commit writes on behalf of this node.
///
/// Spawned by [`GossipAgent::start_consensus_listener`] via [`ConsensusEngine::spawn_listener`].
///
/// `rx_propose` / `rx_commit` are registered **synchronously by the caller**
/// (`start_consensus_listener`) before this task is spawned, so a proposal or
/// commit that arrives in the window between `start_consensus_listener`
/// returning and this task's first poll is queued rather than silently
/// dropped. Registering here instead would reintroduce that race: this node
/// would not vote on (or endorse) signals that arrive before the scheduler
/// first polls the task.
pub(crate) async fn run_consensus_listener(
    ctx:             ConsensusEngine,
    mut cancel:      oneshot::Receiver<()>,
    mut shutdown_rx: watch::Receiver<bool>,
    mut rx_propose:  mpsc::Receiver<Signal>,
    mut rx_commit:   mpsc::Receiver<Signal>,
) {
    // The acceptor's anti-equivocation memory lives on `TaskCtx`, **shared with this node's
    // proposer role** — it used to be task-local here, which let the node accept one value as a
    // voter and self-vote for another as a proposer at the same ballot. See
    // `TaskCtx::consensus_accepted` and `claim_vote`.
    let accepted = Arc::clone(&ctx.task_ctx.consensus_accepted);
    let mut consecutive_abstains: u32 = 0;

    loop {
        tokio::select! { biased;
            _ = &mut cancel                  => break,
            // The `watch::Ref` is dropped inside the block: the arms below await (the acceptor's
            // record is fsynced before it answers), and a `select!` output holding the guard would
            // make this future `!Send`.
            _ = async { let _ = shutdown_rx.wait_for(|v| *v).await; } => break,
            Some(sig) = rx_propose.recv() => {
                // Silent abstain: overloaded node neither votes nor nacks.
                // max_abstain_ballots > 0 caps how many ballots can be skipped in a row.
                if ctx.abstain_when_opaque {
                    let at_cap = ctx.max_abstain_ballots > 0
                        && consecutive_abstains >= ctx.max_abstain_ballots;
                    if !at_cap && ctx.is_overloaded() {
                        consecutive_abstains += 1;
                        ctx.task_ctx.consensus_refused.abstained.fetch_add(1, std::sync::atomic::Ordering::Relaxed);
                        continue;
                    }
                }
                consecutive_abstains = 0;

                // P2: a proposal is answered only for this node's own electorate (`electorate_admits`) — a message
                // without one on an electorate group, or one naming another, is refused by name.
                let (slot, ballot, value, proposer, gate) = match ctx.decode_verify(&sig) {
                    Some(ConsensusMsg::PrepareTerm { slot, ballot, proposer }) => {
                        match ctx.electorate_admits(&sig.scope, &slot, None, &proposer, None, None) {
                            Ok(gate) => { ctx.warm_electorate_route(&sig.scope, &proposer); answer_prepare(&ctx, slot, ballot, (proposer, sig.process), gate, false).await },
                            Err(own) => refuse_stale(&ctx, slot, proposer, own),
                        }
                        continue;
                    }
                    Some(ConsensusMsg::PrepareIn { slot, ballot, proposer, epoch, electorate }) => {
                        match ctx.electorate_admits(&sig.scope, &slot, Some((epoch, electorate)), &proposer, None, None) {
                            Ok(gate) => { ctx.warm_electorate_route(&sig.scope, &proposer); answer_prepare(&ctx, slot, ballot, (proposer, sig.process), gate, false).await },
                            Err(own) => refuse_stale(&ctx, slot, proposer, own),
                        }
                        continue;
                    }
                    Some(ConsensusMsg::CarryPrepare { slot, ballot, proposer, epoch, electorate, predecessor }) => {
                        match ctx.electorate_admits(&sig.scope, &slot, Some((epoch, electorate)), &proposer, None, Some(&predecessor)) {
                            Ok(gate) => { ctx.warm_electorate_route(&sig.scope, &proposer); answer_prepare(&ctx, slot, ballot, (proposer, sig.process), gate, false).await },
                            Err(own) => refuse_stale(&ctx, slot, proposer, own),
                        }
                        continue;
                    }
                    Some(ConsensusMsg::CarryPrepareTagged { slot, ballot, proposer, epoch, electorate, predecessor }) => {
                        match ctx.electorate_admits(&sig.scope, &slot, Some((epoch, electorate)), &proposer, None, Some(&predecessor)) {
                            Ok(gate) => { ctx.warm_electorate_route(&sig.scope, &proposer); answer_prepare(&ctx, slot, ballot, (proposer, sig.process), gate, true).await },
                            Err(own) => refuse_stale(&ctx, slot, proposer, own),
                        }
                        continue;
                    }
                    Some(ConsensusMsg::CarryManifestRequest { group, successor, proposer, after, nonce }) => {
                        answer_manifest(&ctx, group, successor, proposer, after, nonce).await;
                        continue;
                    }
                    Some(ConsensusMsg::ProposeTerm { slot, ballot, envelope, proposer }) => {
                        // An envelope for another slot is not a proposal for this one.
                        if crate::consensus_life::Envelope::decode(&envelope).is_none_or(|e| *e.slot != *slot) {
                            continue;
                        }
                        match ctx.electorate_admits(&sig.scope, &slot, None, &proposer, Some((&envelope, true)), None) {
                            Ok(gate) => { ctx.warm_electorate_route(&sig.scope, &proposer); (slot, ballot, envelope, proposer, gate) }
                            Err(own) => { refuse_stale(&ctx, slot, proposer, own); continue; }
                        }
                    }
                    Some(ConsensusMsg::ProposeIn { slot, ballot, envelope, proposer, epoch, electorate }) => {
                        if crate::consensus_life::Envelope::decode(&envelope).is_none_or(|e| *e.slot != *slot) {
                            continue;
                        }
                        match ctx.electorate_admits(&sig.scope, &slot, Some((epoch, electorate)), &proposer, Some((&envelope, true)), None) {
                            Ok(gate) => { ctx.warm_electorate_route(&sig.scope, &proposer); (slot, ballot, envelope, proposer, gate) }
                            Err(own) => { refuse_stale(&ctx, slot, proposer, own); continue; }
                        }
                    }
                    Some(ConsensusMsg::CarryPropose { slot, ballot, envelope, proposer, epoch, electorate, predecessor }) => {
                        if crate::consensus_life::Envelope::decode(&envelope).is_none_or(|e| *e.slot != *slot) {
                            continue;
                        }
                        match ctx.electorate_admits(&sig.scope, &slot, Some((epoch, electorate)), &proposer, Some((&envelope, true)), Some(&predecessor)) {
                            Ok(gate) => { ctx.warm_electorate_route(&sig.scope, &proposer); (slot, ballot, envelope, proposer, gate) }
                            Err(own) => { refuse_stale(&ctx, slot, proposer, own); continue; }
                        }
                    }
                    _ => continue,
                };
                #[cfg(test)]
                test_hold_proposal(&ctx.task_ctx.node_id, &slot).await;
                // A slot whose forgotten promise was detected is not voted until the next start (`acceptor_guard`).
                if crate::agent::acceptor_guard::withheld(&ctx.task_ctx, &slot) { continue; }
                // Claim this node's single vote at this ballot. Refuses a stale ballot OR an
                // equal-ballot proposal for a DIFFERENT value than we already accepted: casting a
                // second vote at one ballot for another value lets two proposers each reach quorum
                // with an overlapping voter and both Commit different values — a single-decree
                // safety violation (audit 2026-07-15 pass 2). The claim goes through the *shared*
                // memory, so this node's proposer role cannot cast a second, conflicting vote.
                // A live commit of a different value refuses the proposal outright: the slot is
                // decided, whatever ballot the proposal carries.
                let proposed_raw = raw_of(&value);
                let decided_otherwise = ctx.live_digest(&slot).is_some_and(|d| Some(d) != proposed_raw.as_ref().map(value_digest));
                let floor = ctx.floor(&slot);
                // Through the electorate's gate, in the same `compute` as the claim (P2 round 2, finding 1).
                let gated = if decided_otherwise { Some(false) } else {
                    let made_in = ctx.made_in(gate.as_ref());
                    ctx.claim_gated(gate.as_ref(), || claim_envelope_in(&accepted, &slot, ballot, &value, proposer.id_hash(), floor, made_in))
                };
                if gated.is_none() && let Some(g) = &gate {
                    let digest = crate::agent::electorate::cached(&ctx.task_ctx, &g.group).map_or([0; 32], |d| d.digest());
                    refuse_stale(&ctx, slot, proposer, (g.epoch + 1, digest));
                    continue;
                }
                let claimed = gated == Some(true);
                if !claimed {
                    // Report what we hold, so the proposer can **adopt** it at a higher ballot
                    // rather than overwrite it. A `Nack` says only "I have seen a ballot",
                    // which leaves the proposer free to retry with its own value and replace a
                    // value a quorum already accepted.
                    // `None` after a restart: the durable record carries the digest, not the value,
                    // so this node can refuse a conflicting vote but cannot help the proposer adopt.
                    let state = accepted.pin().get(&slot).cloned().unwrap_or_default();
                    emit_refusal(&ctx, &slot, state.promised.max(floor), state.accepted, proposer, true);
                } else {
                    // **Durable before the vote leaves.** A vote that reaches a proposer while this
                    // node's acceptance is unrecorded is exactly the memory a restart would lose —
                    // the proposer counts it, the node forgets it, and after a restart the node can
                    // vote again at the same ballot for another value. Same ordering rule as
                    // "apply to the store, then hand the record to the WAL", one layer up — and
                    // fsynced, so "durable" means the disk, not the store. An acceptance that does
                    // not reach the WAL is not voted; the claim stays, and a re-sent proposal for
                    // the same value re-claims it idempotently.
                    if !ctx.persist_acceptor(&slot).await {
                        note_answer_unrecorded(&slot, ballot, "not voting");
                        continue;
                    }
                    // The shared ballot key, at the same rung the proposer's `raise_ballot` gives it.
                    let ballot_upd = ctx.kv_set_returning(
                        format!("{}{}", consensus_ns::BALLOT, &*slot),
                        encode_ballot(ballot),
                    );
                    ctx.wal_try(&ballot_upd);
                    // The **bound** vote: evidence for one value, and the only vote there is. It carries
                    // this node's locality (`None` when none is configured), which the proposer's Hard
                    // topology gate reads.
                    let bound = ConsensusMsg::VoteForValue {
                        slot:         Arc::clone(&slot),
                        ballot,
                        voter:        ctx.task_ctx.node_id.clone(),
                        value_digest: value_digest(&value),
                        locality:     ctx.self_locality.clone(),
                        asked_by:     sig.process,
                    };
                    // **Where the vote goes**: [`ConsensusEngine::phase2_vote_scope`], the one place it is chosen
                    // (#874; design note §9).
                    let vote = ctx.sign_payload(encode_consensus_msg(&bound));
                    match ctx.phase2_vote_scope(&sig.scope, &proposer) {
                        SignalScope::Individual(proposer) => ctx.answer(consensus_kind::VOTE, proposer, sig.process, vote),
                        scope => ctx.emit(Arc::from(consensus_kind::VOTE), scope, vote),
                    }
                }
            }
            Some(sig) = rx_commit.recv() => {
                let commit_payload = sig.payload.clone();
                let commit_sender = sig.sender.id_hash();
                let Some(ConsensusMsg::CommitTerm { slot, ballot, envelope }) = ctx.decode_verify(&sig) else { continue };
                let Some(env) = crate::consensus_life::Envelope::decode(&envelope) else { continue };
                if *env.slot != *slot { continue; }
                // A record ballot far above every ballot this node observed is counted (detection,
                // not prevention — review finding 9); the record is still written.
                if ballot > DECIDED_FLOOR_ANOMALY_MARGIN {
                    ctx.note_implausible(&slot, ballot, "decision record's ballot");
                }
                // A verified decision's ballot is what the ballot tripwire measures forged keys against.
                ctx.note_verified_ballot(&slot, ballot);
                let top = crate::consensus_life::read_slot(
                    &ctx.task_ctx.kv_state, &slot, mycelium_core::sim_seam::wall_now_ms());
                if let crate::consensus_life::SlotView::Top(t) = &top
                    && t.ballot > DECIDED_FLOOR_ANOMALY_MARGIN {
                        ctx.note_implausible(&slot, t.ballot, "decision record's ballot");
                    }

                // ── Commit-conflict tripwire ─────────────────────────────────
                // A COMMIT of a *newer* decision of another identity while this node's top is live is
                // counted: a raced double-commit, a buggy or forged proposer — or a legitimate handoff
                // whose release marker has not reached this node yet, which looks exactly the same. So
                // it is counted and **written** (row A, review D5): the record is the newer decision's
                // at its own ballot key, so writing it endorses nothing over another decision's key and
                // gives it no fresh HLC to win with. A COMMIT at or below the top only writes a lower
                // record, which no reader takes while the top is held (design §2.3); a renewal keeps
                // the identity. Detection only: Layers I and II stay ignorant of Layer III's laws.
                if let crate::consensus_life::SlotView::Top(t) = &top
                    && !t.ended && t.ballot < ballot && t.env.identity() != env.identity() {
                        ctx.task_ctx.commit_conflicts.fetch_add(
                            1, std::sync::atomic::Ordering::Relaxed,
                        );
                        // Legible-Emergence Phase 2: record the "hot slot" — but ONLY when detectors
                        // are enabled (RT4 zero-overhead-when-off; previously this insert ran
                        // unconditionally while only the ring below was gated) and BOUNDED, so an
                        // attacker committing conflicts to unbounded distinct slot names cannot grow
                        // the map without limit (audit 2026-07-15 pass 5). Retry-safe compute.
                        if ctx.task_ctx.config.emergent_detectors_enabled {
                            const MAX_HOT_SLOTS: usize = 4096;
                            let map = ctx.task_ctx.commit_conflict_slots.pin();
                            if map.get(&slot).is_some() || map.len() < MAX_HOT_SLOTS {
                                map.compute(std::sync::Arc::clone(&slot), |existing| {
                                    let n = existing.map(|(_, v)| *v).unwrap_or(0).saturating_add(1);
                                    papaya::Operation::<u64, ()>::Insert(n)
                                });
                            }
                        }
                        // Phase 3 explain: record the event (gated — the ring only records when
                        // the diagnostics feature is on; RT4 zero-overhead-off).
                        if ctx.task_ctx.config.emergent_detectors_enabled {
                            crate::agent::emergent::record_event(
                                &ctx.task_ctx, "commit_conflict",
                                format!("conflicting COMMIT for live slot {slot} at ballot {ballot}"),
                            );
                        }
                        // Counted, and **still written** (review D5): a legitimate handoff whose release
                        // marker lags the new holder's COMMIT looks exactly like this, and the record
                        // is the newer decision's, at a higher ballot — dropping it would leave this
                        // node reading the old holder. Detection, not prevention.
                        tracing::warn!(
                            slot = %slot, ballot,
                            "commit conflict: a COMMIT of another decision above this node's live one; \
                             written and counted (see SystemStats::commit_conflicts)"
                        );
                    }

                // The learner writes the **decision record** — the committer's bytes, so last-writer-
                // wins between copies decides nothing — and nothing else: never `committed`, never an
                // end. A record key this node holds as a tombstone (collected) stays one. The acceptor's
                // memory is kept (erasing it on commit dropped promises, 2026-10-08 review); it is
                // shrunk only once the decision is over (`collect_finished`, row A).
                // **Never overwrite a tombstone**: a record key this node holds as a tombstone was
                // collected below a higher top, and a late COMMIT must not bring it back.
                let key = crate::consensus_life::record_key(&slot, ballot);
                let collected = ctx.task_ctx.kv_state.store.pin().get(key.as_str()).is_some_and(|e| e.data.is_none());
                if collected { continue; }
                // #1133 step 1 (E2): the verified COMMIT is kept verbatim (bounded), a record already at this ballot
                // that is another decision is a same-ballot split, and after the write the record is judged against the
                // slot's others and this node's own acceptance. Beside `commit_conflicts`, which keeps its meaning.
                let (wall, door) = {
                    #[cfg(feature = "tls")]
                    let signer = ctx.task_ctx.tls.get().and_then(|_| {
                        mycelium_core::serde_fixint::from_slice::<SignedConsensusMsg>(&commit_payload).ok().map(|s| s.signer)
                    });
                    #[cfg(not(feature = "tls"))]
                    let signer: Option<NodeId> = None;
                    let verified = signer.is_some();
                    let signed = (commit_payload.len() <= crate::agent::split_decision::MAX_COMMIT_BYTES)
                        .then(|| commit_payload.clone());
                    let wall = mycelium_core::sim_seam::wall_now_ms();
                    ctx.task_ctx.split_decisions.note_commit(&slot, ballot, signer.clone(), signed, verified, wall);
                    let door = crate::agent::split_decision::Door::Committed { signer, claimed_sender: commit_sender };
                    ctx.task_ctx.split_decisions.before_write(&ctx.task_ctx, &slot, ballot, &env, door.clone(), wall);
                    (wall, door)
                };
                let (record, external) = env.stored();
                // Applied, then handed to the WAL (review D7: a learner's copy reached disk only with the
                // next snapshot); collection fsyncs the top before relying on it.
                if ctx.get(&crate::consensus_life::sentinel_key(&slot)).is_none() {
                    let upd = ctx.kv_set_returning(crate::consensus_life::sentinel_key(&slot),
                        Bytes::from_static(&crate::consensus_life::SENTINEL));
                    ctx.wal_try(&upd);
                }
                if let Some(v) = external {
                    let upd = ctx.kv_set_returning(crate::consensus_life::value_key(&slot, &env.value_digest), v);
                    ctx.wal_try(&upd);
                }
                let upd = ctx.kv_set_returning(key, record);
                ctx.wal_try(&upd);
                ctx.task_ctx.split_decisions.note_record(&ctx.task_ctx, &slot, ballot, door, wall);
                let _ = ctx.record_decided(&slot, ballot).await;
                // A migration's completion learned here: the predecessor's records this member will need after the
                // predecessor is gone go to stable storage now (review of #606, finding 4).
                if crate::agent::electorate::parse_carried_slot(&slot).is_some()
                    && let Some(c) = env.value.as_ref().and_then(|v| Completion::decode(v)) {
                        let _ = ctx.sync_migration_records(&c).await;
                    }
            }
        }
    }
}

#[cfg(test)]
#[path = "consensus_settle_tests.rs"]
mod settle_tests;

#[cfg(test)]
mod topology_tests {
    use super::*;
    use crate::locality::LocalityPath;

    fn nid(port: u16) -> NodeId {
        NodeId::new("127.0.0.1", port).expect("valid loopback NodeId")
    }

    fn loc(segs: &[&str]) -> LocalityPath {
        LocalityPath::new(segs.iter().copied())
    }

    #[test]
    fn distinct_domains_counts_unique_segments() {
        let mut voters: AHashMap<NodeId, Option<LocalityPath>> = AHashMap::new();
        voters.insert(nid(1), Some(loc(&["eu", "az1"])));
        voters.insert(nid(2), Some(loc(&["eu", "az2"])));
        voters.insert(nid(3), Some(loc(&["eu", "az1"])));
        // depth 0 (region): all "eu" → 1 domain
        assert_eq!(distinct_domains_at_depth(&voters, 0), 1);
        // depth 1 (az): "az1" + "az2" → 2 domains
        assert_eq!(distinct_domains_at_depth(&voters, 1), 2);
        // depth 2 (out of bounds for all): 0 domains
        assert_eq!(distinct_domains_at_depth(&voters, 2), 0);
    }

    #[test]
    fn distinct_domains_ignores_unknown_locality() {
        let mut voters: AHashMap<NodeId, Option<LocalityPath>> = AHashMap::new();
        voters.insert(nid(1), Some(loc(&["eu"])));
        voters.insert(nid(2), None); // no locality
        voters.insert(nid(3), Some(loc(&["us"])));
        assert_eq!(distinct_domains_at_depth(&voters, 0), 2);
    }

    #[test]
    fn evaluate_gate_soft_always_passes() {
        let voters: AHashMap<NodeId, Option<LocalityPath>> = AHashMap::new();
        let mut policy = GroupTopologyPolicy::default();
        policy.prefer_shared_depth = 0;
        policy.spread_depth = Some(1);
        policy.spread_min_distinct = 3;
        policy.enforcement = TopologyEnforcement::Soft;
        let (passes, _) = evaluate_topology_gate(&voters, &policy);
        assert!(passes, "Soft enforcement must never block");
    }

    #[test]
    fn evaluate_gate_hard_requires_distinct_domains() {
        let mut voters: AHashMap<NodeId, Option<LocalityPath>> = AHashMap::new();
        voters.insert(nid(1), Some(loc(&["eu", "az1"])));
        voters.insert(nid(2), Some(loc(&["eu", "az1"])));
        let mut policy = GroupTopologyPolicy::default();
        policy.prefer_shared_depth = 0;
        policy.spread_depth = Some(1);
        policy.spread_min_distinct = 2;
        policy.enforcement = TopologyEnforcement::Hard;
        let (passes, distinct) = evaluate_topology_gate(&voters, &policy);
        assert!(!passes, "two voters in the same AZ must fail spread_min_distinct=2");
        assert_eq!(distinct, 1);

        voters.insert(nid(3), Some(loc(&["eu", "az2"])));
        let (passes, distinct) = evaluate_topology_gate(&voters, &policy);
        assert!(passes, "adding a voter in a different AZ should satisfy the gate");
        assert_eq!(distinct, 2);
    }

    #[test]
    fn evaluate_gate_hard_missing_spread_depth_passes() {
        // Hard with spread_depth = None should never be constructable via
        // GossipConfig::validate, but if it somehow appears at runtime (hot-reload
        // bug), the gate falls through to pass rather than stall production.
        let voters: AHashMap<NodeId, Option<LocalityPath>> = AHashMap::new();
        let mut policy = GroupTopologyPolicy::default();
        policy.prefer_shared_depth = 0;
        policy.spread_depth = None;
        policy.spread_min_distinct = 2;
        policy.enforcement = TopologyEnforcement::Hard;
        let (passes, _) = evaluate_topology_gate(&voters, &policy);
        assert!(passes);
    }

    #[test]
    fn evaluate_gate_hard_legacy_vote_doesnt_contribute_diversity() {
        // A voter with locality: None (it has no configured locality) cannot contribute to the diversity count.
        let mut voters: AHashMap<NodeId, Option<LocalityPath>> = AHashMap::new();
        voters.insert(nid(1), Some(loc(&["eu"])));
        voters.insert(nid(2), None);
        voters.insert(nid(3), None);
        let mut policy = GroupTopologyPolicy::default();
        policy.prefer_shared_depth = 0;
        policy.spread_depth = Some(0);
        policy.spread_min_distinct = 2;
        policy.enforcement = TopologyEnforcement::Hard;
        let (passes, distinct) = evaluate_topology_gate(&voters, &policy);
        assert!(!passes);
        assert_eq!(distinct, 1, "only the EU voter contributes diversity; the two votes without a locality do not");
    }
}

#[cfg(test)]
mod lease_tests {
    use super::*;
    use crate::store::{KvState, StoreEntry};

    fn put(kv: &KvState, key: &str, value: &[u8], ts_ms: u64) {
        kv.store.pin().insert(
            Arc::from(key),
            StoreEntry {
                data:      Some(Bytes::copy_from_slice(value)),
                timestamp: crate::hlc::pack(ts_ms, 0),
            },
        );
    }

    /// **A slot whose decision record is not here is unknown**, whatever its committed and lease keys say (#1201's review).
    /// Seen failing first: live, and permanent when the lease key had not arrived.
    #[test]
    fn a_committed_key_without_its_record_is_no_decision() {
        for lease in [None, Some(5_000u64.to_le_bytes())] {
            let kv = KvState::new(1024);
            put(&kv, "consensus/committed/cfg", b"v1", mycelium_core::sim_seam::wall_now_ms());
            if let Some(ms) = lease { put(&kv, "consensus/lease/cfg", &ms, mycelium_core::sim_seam::wall_now_ms()); }
            assert!(live_committed_value(&kv, "cfg").is_none() && live_digest(&kv, "cfg").is_none(), "read as decided, lease {lease:?}");
        }
    }

    #[test]
    fn decode_lease_roundtrip_and_malformed() {
        assert_eq!(decode_lease_ms(&encode_lease_ms(86_400_000)), Some(86_400_000));
        assert_eq!(decode_lease_ms(&Bytes::from_static(b"short")), None);
        assert_eq!(decode_lease_ms(&Bytes::new()), None);
    }
}

/// Distinct accepts a group of `n` members needs at fraction `frac` for a **safe
/// (intersecting)** quorum. `floor(n·frac)+1`, floored at strict majority so a small
/// fraction can never yield two disjoint quorums (which would split-brain the slot).
/// At `frac == 0.5` this is exactly `n/2 + 1` — matching the main path's
/// `compute_quorum_size`; the old `ceil(n·frac)` under-counted on even n (`ceil(4·0.5)=2`
/// allowed disjoint `{A,B}`/`{C,D}` — audit 2026-07-15).
pub(crate) fn cross_group_quorum(n: usize, frac: f32) -> usize {
    (((n as f32) * frac).floor() as usize + 1)
        .max(n / 2 + 1)
        .min(n.max(1))
}

#[cfg(test)]
mod cross_group_tests {
    use super::GroupQuorum;

    // Helper: mirrors the quorum check in ConsensusEngine::cross_propose (shared code).
    fn quorum_met(accepts: usize, member_count: usize, frac: f32) -> bool {
        accepts >= super::cross_group_quorum(member_count, frac)
    }

    /// Regression (audit 2026-07-15): a fraction-0.5 quorum on EVEN n must exceed n/2 so any
    /// two quorums intersect — the old `ceil(n·0.5)` allowed disjoint majorities to both commit.
    #[test]
    fn regression_even_n_quorum_intersects() {
        assert!(!quorum_met(2, 4, 0.5), "2 of 4 is a non-intersecting quorum (split-brain)");
        assert!( quorum_met(3, 4, 0.5), "3 of 4 is strict majority");
        assert!(!quorum_met(1, 2, 0.5), "1 of 2 is a minority");
        assert!( quorum_met(2, 2, 0.5));
        // exactly matches the main path (compute_quorum_size) at 0.5, every n:
        for n in 1..=12 { assert_eq!(super::cross_group_quorum(n, 0.5), n / 2 + 1, "n={n}"); }
        // supermajority fractions stay at or above strict majority (still safe):
        assert!(super::cross_group_quorum(6, 0.67) > 6 / 2);
    }

    #[test]
    fn strict_majority_requires_ceil_half_plus_one() {
        // 5-member group at quorum=0.5 → ceil(2.5) = 3 required
        assert!(!quorum_met(2, 5, 0.5), "2/5 must not satisfy majority");
        assert!( quorum_met(3, 5, 0.5), "3/5 must satisfy majority");
        assert!( quorum_met(5, 5, 0.5), "5/5 trivially satisfies");
    }

    #[test]
    fn unanimous_requires_all_members() {
        assert!(!quorum_met(4, 5, 1.0), "4/5 must not satisfy unanimous");
        assert!( quorum_met(5, 5, 1.0), "5/5 must satisfy unanimous");
    }

    #[test]
    fn single_member_group_always_needs_one_accept() {
        // ceil(1 * 0.5) = 1, not 0
        assert!(!quorum_met(0, 1, 0.5), "0 accepts in a 1-member group must fail");
        assert!( quorum_met(1, 1, 0.5));
    }

    #[test]
    fn empty_group_clamps_to_one_required() {
        // member_count=0 → .max(1) ensures needed=1, not 0 (no free commit)
        assert!(!quorum_met(0, 0, 0.5));
    }

    #[test]
    fn all_groups_must_individually_reach_quorum() {
        let group_a_ok = quorum_met(3, 5, 0.5); // ceil(2.5)=3 → passes
        let group_b_ok = quorum_met(2, 5, 0.5); // ceil(2.5)=3 → fails
        assert!( group_a_ok);
        assert!(!group_b_ok);
        assert!(!(group_a_ok && group_b_ok), "overall must fail when any group misses quorum");
    }

    #[test]
    fn group_quorum_struct_fields() {
        let gq = GroupQuorum { group: "compliance".into(), quorum: 0.75, veto: true };
        assert_eq!(gq.group, "compliance");
        assert!((gq.quorum - 0.75).abs() < f32::EPSILON);
        assert!(gq.veto);
    }
}

#[cfg(test)]
mod consensus_msg_auth_tests {
    use super::*;

    fn id(p: u16) -> NodeId { NodeId::new("127.0.0.1", p).unwrap() }

    /// **A vote for A cannot authorise B** — the single-decree safety property, as a decision over
    /// the exact predicate the collector uses.
    ///
    /// The defect this pins: a vote used to name a `(slot, ballot)` and a voter and
    /// nothing else, and the collector matched on `(slot, ballot)` alone before committing **its
    /// own** value. Ballots come from a shared KV key (`read_ballot + 1`), so two concurrent
    /// proposers pick the same ballot **by construction**; votes go to the group scope, so both
    /// proposers receive every vote. One voter's single vote therefore counted toward two
    /// different values at one ballot, and both proposers reached quorum.
    ///
    /// `may_cast_vote` was not enough, and it is worth being precise about why: it stopped the
    /// *voter* accepting two values at a ballot, but the vote it did cast never said **which**
    /// value it accepted, so it could not stop the *counting*. Nor does the NACK the voter sends
    /// the second proposer — a proposer acts on `seen_ballot > ballot`, and that NACK carries an
    /// **equal** ballot, so it is ignored while the broadcast vote is still counted.
    #[test]
    fn a_vote_for_one_value_cannot_authorise_another() {
        let voter = id(7);
        let v_a = Bytes::from_static(b"value-A");
        let v_b = Bytes::from_static(b"value-B");
        let slot: Arc<str> = Arc::from("leader/g");

        let vote_for_a = ConsensusMsg::VoteForValue {
            slot: Arc::clone(&slot), ballot: 1, voter: voter.clone(),
            value_digest: value_digest(&v_a), locality: None, asked_by: 1,
        };

        // The collector's predicate, stated once: a vote counts for `value` only when its digest
        // is the digest of `value`.
        let counts_for = |msg: &ConsensusMsg, value: &Bytes| -> bool {
            matches!(msg, ConsensusMsg::VoteForValue { value_digest: d, .. } if *d == value_digest(value))
        };

        assert!(counts_for(&vote_for_a, &v_a), "a vote counts for the value it names");
        assert!(
            !counts_for(&vote_for_a, &v_b),
            "a vote for A must NOT contribute to B's quorum, even at the same slot and ballot",
        );

    }

    /// **Whose clock is asked about, and when** ([`ConsensusResult::ClockApart`]): this proposal's own value, until its own acceptor has it. Another
    /// proposer's value goes on whatever the clocks say, and so does its own once it is accepted: a later ballot must carry it. And what it was given
    /// at the beginning must fit the clock still: a clock that is set right meanwhile agrees with the others, and the envelope does not.
    #[tokio::test]
    async fn only_its_own_unaccepted_value_waits_for_clocks() {
        use crate::consensus_life::{Envelope, Term};
        let a = crate::GossipAgent::new(NodeId::new("127.0.0.1", crate::test_util::alloc_port()).unwrap(), crate::GossipConfig::default());
        let engine = crate::agent::electorate::engine(&a.task_ctx);
        let bound = a.task_ctx.config.max_clock_drift_ms;
        let mut end = Ending::new(Duration::ZERO);
        assert_eq!((engine.asks_clocks("s", true, &end, None), engine.asks_clocks("s", false, &end, None)), (Some(bound), None));
        end.claimed = true;
        assert_eq!(engine.asks_clocks("s", true, &end, None), None, "its own acceptor has it: it must be carried");

        let now = mycelium_core::sim_seam::wall_now_ms();
        let began = mycelium_core::sim_seam::mono_instant();
        let own = |built: u64, token: u64| Envelope::new("s", Bytes::from_static(b"v"), Term::Lease { ms: 5_000, expires_at_ms: built + 5_000 }, 1, a.node_id().clone(), mycelium_core::hlc::pack(token, 0));
        let fits = |e: &Envelope| engine.clock_still_fits(e, &began, bound);
        assert!(fits(&own(now, now)).is_ok());
        assert!(fits(&own(now + bound - 1_000, now + 2 * bound - 1_000)).is_ok(), "inside both bounds");
        assert!(fits(&own(now + bound + 5_000, now)).unwrap_err().contains("was set"), "the end, from a clock that was ahead");
        assert!(fits(&own(now - bound - 5_000, now)).unwrap_err().contains("was set"), "and from one that was behind");
        assert!(fits(&own(now, now + 2 * bound + 5_000)).unwrap_err().contains("restart"), "the token");
    }

    /// An acceptor's clock is held against the time between the question and its answer: a slow answer is no clock that is wrong.
    #[test]
    fn a_clock_is_apart_only_outside_the_time_it_was_asked_in() {
        let (me, other) = (NodeId::new("127.0.0.1", 1).unwrap(), NodeId::new("127.0.0.1", 2).unwrap());
        for (at, agrees) in [(1_000, true), (901, true), (6_099, true), (899, false), (6_101, false), (1 << 63, false), (u64::MAX, false)] {
            let mut c = Clocks { bound_ms: 100, asked_ms: 1_000, agree: [me.clone()].into_iter().collect(), apart: AHashSet::new(), last: None, ahead: false, by_ms: 0 };
            c.heard(other.clone(), at, 6_000);
            assert_eq!((c.agree.contains(&other), c.apart.contains(&other)), (agrees, !agrees), "{at}");
            assert!(agrees || c.said().contains(if at > 6_000 { " behind " } else { " ahead of " }), "{at}: {}", c.said());
        }
    }

    /// **The bytes of every consensus message**, and of the envelope they are signed in, as `tests/fixtures/wire/13.txt`
    /// pins them; each is written so and read back as the same message.
    #[test]
    fn every_consensus_message_is_the_pinned_bytes() {
        use ConsensusMsg as M;
        let (slot, old, new) = (|| Arc::<str>::from("lock/x"), || Arc::<str>::from("old"), || Arc::<str>::from("new"));
        let (voter, proposer) = (NodeId::new("127.0.0.1", 9001).unwrap(), NodeId::new("127.0.0.1", 9002).unwrap());
        let (d1, d2, d3) = ([0x11; 32], [0x22; 32], [0x33; 32]);
        let decision = |term| {
            let e = crate::consensus_life::Envelope::new("lock/x", Bytes::from_static(b"a value"), term, 3, proposer.clone(), 70);
            assert_eq!(crate::consensus_life::Envelope::decode(&e.encode()).as_ref(), Some(&e));
            e.encode()
        };
        let v = decision(crate::consensus_life::Term::Lease { ms: 30_000, expires_at_ms: 1_800_000_030_000 });
        let permanent = decision(crate::consensus_life::Term::Permanent);
        let tagged = |accepted_ballot, accepted_digest, accepted_is_envelope, made_in| M::PrepareAckTagged {
            slot: slot(), ballot: 5, voter: voter.clone(), accepted_ballot, accepted_digest, accepted: None,
            accepted_is_envelope, committed_digest: None, made_in, asked_by: 0x1122334455667788,
        };
        let entry = ManifestEntry {
            slot: slot(), tagged: false, promised: 6, promised_to: Some(77), accepted_ballot: 5, accepted_digest: Some(d1),
            accepted_value: Some(v.clone()), accepted_is_envelope: true,
        };
        let sent = [
            M::Nack { slot: slot(), seen_ballot: 9 },
            M::VoteForValue { slot: slot(), ballot: 5, voter: voter.clone(), value_digest: d1,
                locality: Some(LocalityPath { segments: vec![Arc::from("eu"), Arc::from("eu-1")] }), asked_by: 0x1122334455667788 },
            M::VoteForValue { slot: slot(), ballot: 5, voter: voter.clone(), value_digest: d1, locality: None, asked_by: 0 },
            M::PrepareTerm { slot: slot(), ballot: 5, proposer: proposer.clone() },
            M::PrepareAckTerm { slot: slot(), ballot: 5, voter: voter.clone(), accepted_ballot: 4, accepted_digest: Some(d1),
                accepted: Some(v.clone()), accepted_is_envelope: true, committed_digest: Some(d2), asked_by: 0x1122334455667788, at_ms: 1_800_000_000_000 },
            M::ProposeTerm { slot: slot(), ballot: 5, envelope: v.clone(), proposer: proposer.clone() },
            M::PromiseTerm { slot: slot(), seen_ballot: 9, accepted_ballot: 4, accepted: Some(v.clone()), accepted_is_envelope: false },
            M::CommitTerm { slot: slot(), ballot: 5, envelope: v.clone() },
            M::CommitTerm { slot: slot(), ballot: 5, envelope: permanent },
            M::PrepareIn { slot: slot(), ballot: 5, proposer: proposer.clone(), epoch: 4, electorate: d3 },
            M::ProposeIn { slot: slot(), ballot: 5, envelope: v.clone(), proposer: proposer.clone(), epoch: 4, electorate: d3 },
            M::StaleElectorate { slot: slot(), voter: voter.clone(), epoch: 4, electorate: d3 },
            M::CarryManifestRequest { group: old(), successor: new(), proposer: proposer.clone(), after: Some(slot()), nonce: 8 },
            M::CarryPrepare { slot: slot(), ballot: 5, proposer: proposer.clone(), epoch: 4, electorate: d3, predecessor: old() },
            M::CarryPropose { slot: slot(), ballot: 5, envelope: v, proposer: proposer.clone(), epoch: 4, electorate: d3, predecessor: old() },
            M::CarryManifestPage { group: old(), successor: new(), voter: voter.clone(), after: None, nonce: 8, entries: vec![entry], done: true },
            M::CarryPrepareTagged { slot: slot(), ballot: 5, proposer, epoch: 4, electorate: d3, predecessor: old() },
            tagged(4, Some(d1), true, MadeIn::Group(old())),
            tagged(4, Some(d1), true, MadeIn::NoGroup),
            tagged(0, None, false, MadeIn::Unknown),
        ];
        let pinned = mycelium_core::wire_fixture::read(mycelium_core::wire_fixture::THIS_RELEASE, "consensus/");
        assert_eq!(sent.len(), pinned.len());
        // Every number is used from 0 on, so a variant left out above shows here once it is not the last…
        let mut numbers = std::collections::BTreeSet::new();
        for (msg, (name, bytes)) in sent.iter().zip(&pinned) {
            let written = encode_consensus_msg(msg);
            assert_eq!(&written[..], &bytes[..], "{name}: {msg:?}");
            assert_eq!(format!("{:?}", decode_consensus_msg(&written)), format!("{:?}", Some(msg)), "{name}");
            numbers.insert(u32::from_le_bytes(written[..4].try_into().unwrap()));
        }
        assert!(numbers.iter().copied().eq(0..16), "{numbers:?}");
        // …and the last one here: no message has the next number.
        let next = Bytes::from([&16u32.to_le_bytes()[..], &[0; 200]].concat());
        let why = mycelium_core::serde_fixint::from_slice::<ConsensusMsg>(&next).unwrap_err().to_string();
        assert!(why.contains("16"), "a message of number 16 is not pinned: {why}");

        #[cfg(feature = "tls")]
        {
            let signature = mycelium_core::sig::forge::carry(mycelium_core::sig::Suite::Ed25519, [0xaa; 8], &[0xbb; 64]);
            let signed = SignedConsensusMsg { msg_bytes: encode_consensus_msg(&sent[0]), signer: voter, signature };
            let written = mycelium_core::serde_fixint::to_vec(&signed).unwrap();
            assert_eq!(vec![(String::new(), written.clone())], mycelium_core::wire_fixture::read(mycelium_core::wire_fixture::THIS_RELEASE, "consensus-signed"));
            let read: SignedConsensusMsg = mycelium_core::serde_fixint::from_slice(&written).unwrap();
            assert_eq!((read.msg_bytes, read.signer, read.signature.to_bytes()), (signed.msg_bytes, signed.signer, signed.signature.to_bytes()));
        }
    }

    /// **A node casts at most one vote per ballot, whichever role it is playing.**
    ///
    /// `claim_vote` is the single gate both roles pass through. Before 2026-09-24 they had
    /// *separate* memories: the listener's `seen_ballot`/`voted_value` were task-local, and the
    /// proposer's ballot loop self-voted **unconditionally** without consulting them. A node could
    /// therefore accept `v_X` at ballot 1 as a voter and propose-and-self-vote `v_Y` at ballot 1 as
    /// a proposer — equivocating with itself through the one voter that never has to send a message
    /// to vote, and defeating `VoteForValue`'s binding by the route binding does not cover.
    #[test]
    fn one_node_casts_one_vote_per_ballot_in_either_role() {
        let accepted = AcceptorMemory::new();
        let slot: Arc<str> = Arc::from("leader/g");
        let v_x = Bytes::from_static(b"value-X");
        let v_y = Bytes::from_static(b"value-Y");
        const P: u64 = 1;

        // Acting as an acceptor: accept v_X at ballot 1.
        assert!(claim_vote(&accepted, &slot, 1, &v_x, P, 0), "first claim at a ballot is granted");

        // Acting as a proposer, same node, same ballot, different value — refused. This is the
        // self-vote that used to be unconditional.
        assert!(
            !claim_vote(&accepted, &slot, 1, &v_y, P, 0),
            "a node must not vote for a second value at a ballot it has already voted in",
        );

        // Re-claiming the SAME value at the same ballot is fine — a retransmitted proposal must not
        // look like equivocation.
        assert!(claim_vote(&accepted, &slot, 1, &v_x, P, 0), "idempotent for the same value");

        // A higher ballot is a fresh decision, and may carry a different value.
        assert!(claim_vote(&accepted, &slot, 2, &v_y, P, 0), "a higher ballot may choose anew");
        // …and the memory moved with it: ballot 1 is now stale.
        assert!(!claim_vote(&accepted, &slot, 1, &v_x, P, 0), "a stale ballot cannot be voted in again");
    }

    /// **A proposer at a higher ballot adopts what was already accepted.**
    ///
    /// The adoption rule, as the decision the retry path makes. Before 2026-09-24 a refusal carried
    /// only `Nack { seen_ballot }` — a number — and the retry was `ballot = …max(ballot) + 1` while
    /// **still proposing the proposer's own value**, which never changed across attempts. Acceptors
    /// permit that, because `may_cast_vote` returns `true` for any strictly greater ballot. So a
    /// value a quorum had already accepted at ballot *N* could be replaced at *N+1*.
    ///
    /// The commit record guards the *committed* case, but only once it has propagated; inside that
    /// window the overwrite stands. Preserving the accepted value is what makes the guard
    /// unnecessary rather than merely usually-sufficient.
    #[test]
    fn a_higher_ballot_adopts_the_accepted_value() {
        let mine = Bytes::from_static(b"mine");
        let theirs = Bytes::from_static(b"already-accepted");
        let older = Bytes::from_static(b"older");

        // The rule the retry path applies: adopt when the report's ballot is at least as high as
        // whatever we have already adopted (0 = still carrying our own value).
        let adopt = |adopted_from: u64, reported: Option<(u64, Bytes)>, current: Bytes|
            -> (u64, Bytes) {
            match reported {
                Some((ab, v)) if ab >= adopted_from => (ab, v),
                _ => (adopted_from, current),
            }
        };

        // Nothing reported → keep proposing our own value.
        assert_eq!(adopt(0, None, mine.clone()), (0, mine.clone()));

        // An acceptor reports a value accepted at ballot 3 → we carry it, not ours.
        assert_eq!(
            adopt(0, Some((3, theirs.clone())), mine.clone()),
            (3, theirs.clone()),
            "a value an acceptor already holds outranks the proposer's own",
        );

        // A *lower*-balloted report does not displace a higher one we already adopted.
        assert_eq!(
            adopt(3, Some((1, older)), theirs.clone()),
            (3, theirs.clone()),
            "adoption follows the highest accepted ballot, not the latest message",
        );

        // An equal-balloted report is accepted (idempotent — same decision, restated).
        assert_eq!(adopt(3, Some((3, theirs.clone())), theirs.clone()), (3, theirs));
    }

    /// **The acceptor's memory survives a restart.**
    ///
    /// Without the durable record, *at most one value per ballot* held only for a **process
    /// lifetime**: a node that restarted mid-ballot forgot what it accepted and could vote again,
    /// for a different value, at the same ballot. Every acceptor-side guarantee in classical
    /// consensus depends on that memory being durable; ours was not.
    ///
    /// The round trip below is what a restart actually does — write the record, lose the in-memory
    /// map, recover from the record, and find the conflicting vote still refused.
    #[test]
    fn acceptor_memory_survives_a_restart() {
        let node = id(11);
        let slot: Arc<str> = Arc::from("leader/g");
        let v_x = Bytes::from_static(b"value-X");
        let v_y = Bytes::from_static(b"value-Y");

        const P: u64 = 1;

        // Before the restart: accept v_X at ballot 4 and write the durable record.
        let live = AcceptorMemory::new();
        assert!(claim_vote(&live, &slot, 4, &v_x, P, 0));
        let record = encode_acceptor(&live.pin().get(&slot).cloned().expect("claimed"));
        assert_eq!(accepted_key(&node, &slot), format!("sys/consensus-accepted/{node}/leader/g"));

        // The restart: the map is gone.
        let recovered = AcceptorMemory::new();
        let state = decode_acceptor(&record).expect("a well-formed record");
        recovered.pin().insert(Arc::clone(&slot), state);

        // After the restart: the conflicting vote is still refused…
        assert!(
            !claim_vote(&recovered, &slot, 4, &v_y, P, 0),
            "a restarted node must not vote for a second value at a ballot it already voted in",
        );
        // …the same value is still idempotent…
        assert!(claim_vote(&recovered, &slot, 4, &v_x, P, 0), "equal digests, so the same vote stands");
        // …and a higher ballot is still a fresh decision.
        assert!(claim_vote(&recovered, &slot, 5, &v_y, P, 0));
    }

    /// A recovered record refuses, but cannot help a proposer adopt — safety survives the restart,
    /// that liveness aid does not, and the distinction is deliberate: the record holds a digest so
    /// it is small enough to write on the voting path.
    #[test]
    fn a_recovered_acceptance_reports_no_value() {
        let full = Accepted::Full(Bytes::from_static(b"v"));
        let recovered = Accepted::DigestOnly(value_digest(&Bytes::from_static(b"v")));
        assert_eq!(full.digest(), recovered.digest(), "both answer the equality question");
        assert!(full.value().is_some(), "a live acceptance can be reported in a promise");
        assert!(recovered.value().is_none(), "a recovered one cannot, and must not invent it");
    }

    /// A malformed durable record is **no record**, never a partial one: a half-understood memory
    /// would refuse votes it cannot justify, which is worse than an absent one.
    #[test]
    fn a_malformed_acceptor_record_is_no_record() {
        let good = encode_accepted(7, [9u8; 32]);
        assert_eq!(decode_accepted(&good), Some((7, [9u8; 32])));
        assert!(decode_accepted(&good[..39]).is_none(), "truncated");
        assert!(decode_accepted(&[]).is_none(), "empty");
        let mut long = good.to_vec();
        long.push(0);
        assert!(decode_accepted(&long).is_none(), "over-long is not silently truncated");
    }

    /// The digest is over the value **bytes**, so two proposals that differ at all are
    /// distinguishable — including the empty value, which is a legitimate proposal.
    #[test]
    fn the_value_digest_separates_distinct_proposals() {
        let a = Bytes::from_static(b"x");
        let b = Bytes::from_static(b"y");
        let empty = Bytes::new();
        assert_ne!(value_digest(&a), value_digest(&b));
        assert_ne!(value_digest(&a), value_digest(&empty));
        assert_eq!(value_digest(&a), value_digest(&Bytes::from_static(b"x")),
                   "equal bytes, equal digest — a re-sent vote for the same value still counts");
    }

    /// **A bound vote is still an impersonation risk if the signer is not checked**, so the two
    /// defences compose rather than replace each other.
    #[test]
    fn a_bound_vote_still_requires_its_signer() {
        let a = id(1);
        let b = id(2);
        let msg = ConsensusMsg::VoteForValue {
            slot: Arc::from("s"), ballot: 1, voter: b.clone(),
            value_digest: value_digest(&Bytes::from_static(b"v")), locality: None, asked_by: 0x1122334455667788,
        };
        assert!(signer_authorized(&msg, &b), "signed by its own voter");
        assert!(!signer_authorized(&msg, &a), "one key must not sign another node's bound vote");
    }

    // ── F1: signer must match the vote/propose identity (audit 2026-07-15 pass 2) ──
    #[test]
    fn regression_signer_must_match_vote_and_propose_identity() {
        let a = id(1);
        let b = id(2);
        // A vote naming `b` as voter is authorised ONLY when signed by `b` — an impersonated vote
        // (signed by `a`, claiming voter `b`) is rejected, which is what killed the forged-quorum
        // vector (one key signing N distinct voters).
        let vote = ConsensusMsg::VoteForValue {
            slot: "s".into(), ballot: 1, voter: b.clone(), value_digest: [0; 32], locality: None, asked_by: 0x1122334455667788,
        };
        assert!(signer_authorized(&vote, &b), "a node may vote as itself");
        assert!(!signer_authorized(&vote, &a), "a node may NOT vote as another identity");

        let prop = ConsensusMsg::ProposeTerm { slot: "s".into(), ballot: 1, envelope: Bytes::from_static(b"v"), proposer: b.clone() };
        assert!(signer_authorized(&prop, &b));
        assert!(!signer_authorized(&prop, &a), "a node may not propose as another identity");

        // CommitTerm/Nack carry no per-node authority field (not bound here — CFT, not BFT).
        let commit = ConsensusMsg::CommitTerm { slot: "s".into(), ballot: 1, envelope: Bytes::from_static(b"v") };
        assert!(signer_authorized(&commit, &a));
        assert!(signer_authorized(&ConsensusMsg::Nack { slot: "s".into(), seen_ballot: 1 }, &a));
    }

    /// **Two proposers cannot choose two values for one slot** — the stable-roster case, no
    /// membership change, no restart (fail-first model of the 2026-10-08 finding).
    ///
    /// Five acceptors, quorum three. A chooses `v1` at ballot 1 with `{A, 1, 2}`. B has not seen
    /// the COMMIT, proposes `v2` at ballot 2 to `{B, 2, 3}`: its quorum shares acceptor 2 with A's.
    /// Before the prepare phase, nothing made B learn what acceptor 2 held — a strictly higher
    /// ballot was granted without reporting the accepted value — so B chose `v2` too. Seen failing
    /// on the unfixed code with the proposer of the day modelled as `claim_vote` alone (B chose
    /// `v2`); the round below is the proposer as it is now: `prepare_slot`, then
    /// `choose_after_prepare`, then `claim_vote`.
    #[test]
    fn two_proposers_cannot_choose_two_values_for_one_slot() {
        let slot: Arc<str> = Arc::from("leader/g");
        let v1 = Bytes::from_static(b"v1");
        let v2 = Bytes::from_static(b"v2");
        let acceptors: Vec<AcceptorMemory> = (0..5).map(|_| AcceptorMemory::new()).collect();
        let round = |proposer: u64, members: &[usize], ballot: u64, value: &Bytes| -> Option<Bytes> {
            let mut reports = Vec::new();
            for &i in members {
                match prepare_slot(&acceptors[i], &slot, ballot, proposer, 0) {
                    PrepareOutcome::Promised(acc) => if let Some((b, a)) = acc {
                        reports.push((b, a.digest(), a.value()));
                    },
                    PrepareOutcome::Refused { .. } => return None,
                }
            }
            let value = match choose_after_prepare(value, &reports) {
                Phase1Choice::Keep => value.clone(),
                Phase1Choice::Adopt(_, v) => v,
                Phase1Choice::Blocked => return None,
            };
            let granted = members.iter()
                .filter(|&&i| claim_vote(&acceptors[i], &slot, ballot, &value, proposer, 0))
                .count();
            (granted >= 3).then_some(value)
        };
        let a = round(100, &[0, 1, 2], 1, &v1);
        let b = round(200, &[4, 2, 3], 2, &v2);
        assert_eq!(a.as_ref(), Some(&v1), "A's quorum chose v1");
        assert_eq!(b.as_ref(), Some(&v1), "B's intersecting quorum must choose v1, not v2");
    }

    /// **A promise to a proposer's last process cannot change a decision, if the node keeps its acceptor's record** (`[persistence]`): the
    /// record of the proposer's own acceptance, on disk before its proposal leaves, speaks against it. Without the record it can, so a
    /// promise and a vote count only for the process that asked (`VoteForValue::asked_by`, and the frame's name for a promise).
    ///
    /// P's process asks at ballot 1; acceptors 1 and 2 promise, having accepted nothing, and those two promises are late. On others P proposes `v1`,
    /// which P, 1 and 2 accept: it is chosen. P restarts and asks again at ballot 1 for `v2`, and hears the two late promises.
    #[test]
    fn a_late_promise_to_a_proposers_next_process_is_answered_by_its_own_record() {
        const P: u64 = 100;
        let slot: Arc<str> = Arc::from("leader/g");
        let (v1, v2) = (Bytes::from_static(b"v1"), Bytes::from_static(b"v2"));
        let acceptors: Vec<AcceptorMemory> = (0..5).map(|_| AcceptorMemory::new()).collect();
        for a in &acceptors[..3] { assert!(matches!(prepare_slot(a, &slot, 1, P, 0), PrepareOutcome::Promised(None))); }
        for a in &acceptors[..3] { assert!(claim_vote(a, &slot, 1, &v1, P, 0)); }

        // The next process of P: what it reports of itself, and nothing from the two late promises.
        let next = |own: &AcceptorMemory| match prepare_slot(own, &slot, 1, P, 0) {
            PrepareOutcome::Promised(acc) => acc.map(|(b, a)| (b, a.digest(), a.value())).into_iter().collect::<Vec<_>>(),
            PrepareOutcome::Refused { .. } => panic!("the ballot was promised to P"),
        };
        assert_eq!(choose_after_prepare(&v2, &next(&acceptors[0])), Phase1Choice::Adopt(1, v1), "its record holds v1");
        // With no record it would propose a second value at the ballot v1 was chosen at.
        assert_eq!(choose_after_prepare(&v2, &next(&AcceptorMemory::new())), Phase1Choice::Keep);
        assert!(claim_vote(&acceptors[3], &slot, 1, &v2, P, 0), "TWO: another acceptor takes it");
    }

    /// **A promise binds the acceptor.** After promising ballot 5 to P it refuses any lower
    /// ballot, refuses Q at ballot 5 — the same ballot drawn from the shared key — and still lets
    /// P through, both for a re-sent prepare and for P's accept.
    #[test]
    fn a_promise_refuses_lower_ballots_and_other_proposers() {
        let m = AcceptorMemory::new();
        let slot: Arc<str> = Arc::from("s");
        let v = Bytes::from_static(b"v");
        const P: u64 = 1;
        const Q: u64 = 2;
        assert!(matches!(prepare_slot(&m, &slot, 5, P, 0), PrepareOutcome::Promised(None)));
        assert!(matches!(prepare_slot(&m, &slot, 5, P, 0), PrepareOutcome::Promised(None)),
                "a re-sent prepare from the same proposer is granted again");
        assert!(matches!(prepare_slot(&m, &slot, 5, Q, 0), PrepareOutcome::Refused { promised: 5, .. }),
                "a second proposer at the promised ballot is refused");
        assert!(matches!(prepare_slot(&m, &slot, 4, Q, 0), PrepareOutcome::Refused { promised: 5, .. }));
        assert!(!claim_vote(&m, &slot, 4, &v, P, 0), "an accept below the promise is refused");
        assert!(!claim_vote(&m, &slot, 5, &v, Q, 0), "another proposer's accept at the promised ballot is refused");
        assert!(claim_vote(&m, &slot, 5, &v, P, 0), "the promised proposer's accept is granted");
        assert!(matches!(prepare_slot(&m, &slot, 6, Q, 0), PrepareOutcome::Promised(Some((5, _)))),
                "a higher prepare is granted and reports the acceptance");
        assert!(!claim_vote(&m, &slot, 5, &v, P, 0), "and P's ballot is now below the promise");
    }

    /// **Two proposers on one ballot: only one can assemble a quorum.** Three acceptors, quorum
    /// two; P and Q both draw ballot 1, and their prepares arrive in different orders. Whoever an
    /// acceptor promised first keeps it, so at most one proposer holds two promises — and the other
    /// cannot get its accept through either.
    #[test]
    fn one_ballot_goes_to_one_proposer() {
        let slot: Arc<str> = Arc::from("s");
        let acc: Vec<AcceptorMemory> = (0..3).map(|_| AcceptorMemory::new()).collect();
        const P: u64 = 1;
        const Q: u64 = 2;
        let promised = |i: usize, who: u64| matches!(prepare_slot(&acc[i], &slot, 1, who, 0), PrepareOutcome::Promised(_));
        // Arrival orders: acceptor 0 sees P first, 1 sees Q first, 2 sees P first.
        let (p0, q0) = (promised(0, P), promised(0, Q));
        let (q1, p1) = (promised(1, Q), promised(1, P));
        let (p2, q2) = (promised(2, P), promised(2, Q));
        assert_eq!([p0, p1, p2].iter().filter(|x| **x).count(), 2, "P holds a quorum");
        assert_eq!([q0, q1, q2].iter().filter(|x| **x).count(), 1, "Q holds only acceptor 1");
        let vq = Bytes::from_static(b"q");
        let q_accepts = (0..3).filter(|&i| claim_vote(&acc[i], &slot, 1, &vq, Q, 0)).count();
        assert!(q_accepts < 2, "Q cannot get a quorum to accept at P's ballot");
    }

    /// The durable record carries the promise as well as the acceptance, so a restart cannot
    /// break a promise; and a pre-2.30.0 acceptance-only record still reads, as a promise at the
    /// accepted ballot to no named proposer.
    #[test]
    fn a_promise_survives_a_restart() {
        let slot: Arc<str> = Arc::from("s");
        let live = AcceptorMemory::new();
        const P: u64 = 1;
        const Q: u64 = 2;
        assert!(matches!(prepare_slot(&live, &slot, 7, P, 0), PrepareOutcome::Promised(None)));
        let record = encode_acceptor(&live.pin().get(&slot).cloned().unwrap());
        let recovered = AcceptorMemory::new();
        recovered.pin().insert(Arc::clone(&slot), decode_acceptor(&record).expect("record"));
        let v = Bytes::from_static(b"v");
        assert!(!claim_vote(&recovered, &slot, 6, &v, Q, 0), "a lower ballot is still refused after a restart");
        assert!(!claim_vote(&recovered, &slot, 7, &v, Q, 0), "so is another proposer at the promised ballot");
        assert!(claim_vote(&recovered, &slot, 7, &v, P, 0));

        let legacy = decode_acceptor(&encode_accepted(4, value_digest(&v))).expect("legacy record");
        assert_eq!((legacy.promised, legacy.promised_to), (4, None));
        let m = AcceptorMemory::new();
        m.pin().insert(Arc::clone(&slot), legacy);
        assert!(!claim_vote(&m, &slot, 4, &Bytes::from_static(b"other"), Q, 0), "a different value at the old ballot is refused");
        assert!(claim_vote(&m, &slot, 4, &v, Q, 0), "the same value is not");
    }

    /// The current record's shape is checked, never half-read: a wrong tag, a flag that is not
    /// 0 or 1, an acceptance above the promise, or a wrong length is no record.
    #[test]
    fn a_malformed_promise_record_is_no_record() {
        let st = AcceptorSlot {
            promised: 9, promised_to: Some(3),
            accepted: Some((8, Accepted::DigestOnly(value_digest(&Bytes::from_static(b"v"))))),
            groups: Vec::new(), made_in: crate::consensus::MadeIn::Unknown,
        };
        let good = encode_acceptor(&st).to_vec();
        let back = decode_acceptor(&good).expect("round trip");
        assert_eq!((back.promised, back.promised_to), (9, Some(3)));
        assert_eq!(back.accepted.map(|(b, a)| (b, a.digest())), Some((8, value_digest(&Bytes::from_static(b"v")))));
        let mut bad_tag = good.clone(); bad_tag[0] = 0x03;
        assert!(decode_acceptor(&bad_tag).is_none());
        let mut bad_flag = good.clone(); bad_flag[9] = 2;
        assert!(decode_acceptor(&bad_flag).is_none());
        let mut above = good.clone(); above[19..27].copy_from_slice(&10u64.to_le_bytes());
        assert!(decode_acceptor(&above).is_none(), "an acceptance above the promise is incoherent");
        assert!(decode_acceptor(&good[..good.len() - 1]).is_none());
    }

    /// **A slot tagged with its electorate groups survives a restart** (P2 migration, step 2): the `0x04` record
    /// carries the groups and the value, in either acceptance shape and with none; an untagged slot still writes
    /// the `0x02`/`0x03` record 2.32.0 wrote; and a tagged record with no groups, an unsorted set, a name with `/`
    /// or a truncated name is no record.
    #[test]
    fn a_tagged_acceptor_record_round_trips_and_an_untagged_one_is_unchanged() {
        let v = Bytes::from_static(b"value");
        let env = crate::consensus_life::Envelope::new("work/x", v.clone(), crate::consensus_life::Term::Permanent, 2, id(1), 7).encode();
        let groups: Vec<Arc<str>> = vec![Arc::from("council"), Arc::from("old")];
        for accepted in [None, Some((4, Accepted::Full(v.clone()))), Some((4, Accepted::Envelope(env.clone()))), Some((4, Accepted::DigestOnly([9; 32])))] {
            let st = AcceptorSlot { promised: 5, promised_to: Some(2), accepted: accepted.clone(), groups: groups.clone(), made_in: crate::consensus::MadeIn::Unknown };
            let rec = encode_acceptor(&st);
            assert_eq!(rec[0], 0x04);
            let back = decode_acceptor(&rec).expect("a tagged record round-trips");
            assert_eq!((back.promised, back.promised_to, back.groups), (5, Some(2), groups.clone()));
            assert_eq!(back.accepted.as_ref().map(|(b, a)| (*b, a.digest())), accepted.as_ref().map(|(b, a)| (*b, a.digest())));
            match (&back.accepted, &accepted) {
                (Some((_, Accepted::Envelope(a))), Some((_, Accepted::Envelope(b)))) | (Some((_, Accepted::Full(a))), Some((_, Accepted::Full(b)))) => assert_eq!(a, b),
                (Some((_, Accepted::DigestOnly(_))), Some((_, Accepted::DigestOnly(_)))) | (None, None) => {}
                other => panic!("the acceptance shape changed: {other:?}"),
            }
        }
        let untagged = AcceptorSlot { promised: 5, promised_to: Some(2), accepted: Some((4, Accepted::Envelope(env.clone()))), groups: Vec::new(), made_in: crate::consensus::MadeIn::Unknown };
        assert_eq!(encode_acceptor(&untagged)[0], 0x03, "an untagged slot writes the 2.32.0 record");
        let st = AcceptorSlot { promised: 5, promised_to: Some(2), accepted: Some((4, Accepted::Envelope(env))), groups: groups.clone(), made_in: crate::consensus::MadeIn::Unknown };
        let good = encode_acceptor(&st).to_vec();
        let mut none = good.clone(); none[ACCEPTOR_RECORD_LEN + 1] = 0;
        assert!(decode_acceptor(&none).is_none(), "a tagged record names at least one group");
        let unsorted = AcceptorSlot { groups: vec![Arc::from("old"), Arc::from("council")], ..st.clone() };
        assert!(decode_acceptor(&encode_acceptor(&unsorted)).is_none(), "the groups are sorted");
        let slash = AcceptorSlot { groups: vec![Arc::from("a/b")], ..st.clone() };
        assert!(decode_acceptor(&encode_acceptor(&slash)).is_none());
        let cut = &good[..ACCEPTOR_RECORD_LEN + 2 + 2 + 3];
        assert!(decode_acceptor(cut).is_none(), "a truncated name is no record");
        let tagged_memory: AcceptorMemory = papaya::HashMap::new();
        let slot: Arc<str> = Arc::from("work/x");
        tag_slot_group(&tagged_memory, &slot, &Arc::from("old"));
        tag_slot_group(&tagged_memory, &slot, &Arc::from("council"));
        tag_slot_group(&tagged_memory, &slot, &Arc::from("old"));
        assert_eq!(tagged_memory.pin().get(&slot).map(|s| s.groups.clone()), Some(groups), "tagged once each, sorted");
        assert!(claim_vote(&tagged_memory, &slot, 3, &v, 1, 0), "a claim keeps the tags");
        assert_eq!(tagged_memory.pin().get(&slot).map(|s| s.groups.len()), Some(2));
    }

    /// **The `0x05` acceptor record** (CR30): an acceptance with the group it was made in — an electorate group, or
    /// none — round-trips, with and without tags and with the value or only its digest; an acceptance whose group is
    /// not recorded writes the record 2.40.0 wrote, byte for byte; a malformed one is no record.
    ///
    /// **A release before 2.41.0 reads `0x05` as no record at all**: its `decode_acceptor` accepts a 40-byte legacy
    /// record or a first byte of `0x02`, `0x03` or `0x04` and nothing else (the match below is that release's). So a
    /// node writes `0x05` only when told to (`GossipConfig::consensus_record_acceptance_group`).
    #[test]
    fn an_acceptor_record_carries_the_group_its_acceptance_was_made_in() {
        let env = crate::consensus_life::Envelope::new(
            "work/x", Bytes::from_static(b"v"), crate::consensus_life::Term::Permanent, 4, NodeId::new("127.0.0.1", 1).unwrap(), 9,
        ).encode();
        let tags: Vec<Arc<str>> = vec![Arc::from("new"), Arc::from("old")];
        let v2_40_reads = |rec: &[u8]| rec.len() == 40 || matches!(rec.first(), Some(0x02..=0x04));
        for made_in in [MadeIn::NoGroup, MadeIn::Group(Arc::from("new"))] {
            for groups in [Vec::new(), tags.clone()] {
                for accepted in [Accepted::Envelope(env.clone()), Accepted::Full(Bytes::from_static(b"raw")), Accepted::DigestOnly([7; 32])] {
                    let st = AcceptorSlot { promised: 5, promised_to: Some(2), accepted: Some((4, accepted.clone())), groups: groups.clone(), made_in: made_in.clone() };
                    let rec = encode_acceptor(&st);
                    assert_eq!(rec[0], 0x05);
                    assert!(!v2_40_reads(&rec), "a 2.40.0 node reads it as no record");
                    let back = decode_acceptor(&rec).expect("a 0x05 record round-trips");
                    assert_eq!((back.promised, back.promised_to, &back.groups, &back.made_in), (5, Some(2), &groups, &made_in));
                    let (b, a) = back.accepted.expect("the acceptance");
                    assert_eq!((b, a.digest(), a.value()), (4, accepted.digest(), accepted.value()));
                    assert_eq!(matches!(a, Accepted::Envelope(_)), matches!(accepted, Accepted::Envelope(_)));
                    // Not recorded: the record 2.40.0 wrote.
                    let unrecorded = AcceptorSlot { made_in: MadeIn::Unknown, ..st.clone() };
                    let old = encode_acceptor(&unrecorded);
                    let want = if !groups.is_empty() { 0x04 } else if matches!(accepted, Accepted::Envelope(_)) { 0x03 } else { 0x02 };
                    assert_eq!(old[0], want);
                    assert!(v2_40_reads(&old));
                    assert_eq!(decode_acceptor(&old).map(|s| s.made_in), Some(MadeIn::Unknown), "an older record's group is unknown");
                }
            }
        }
        // A promise alone records no group: `0x05` is written only beside an acceptance.
        let promise = AcceptorSlot { promised: 5, promised_to: Some(2), accepted: None, groups: tags.clone(), made_in: MadeIn::Group(Arc::from("new")) };
        assert_eq!(encode_acceptor(&promise)[0], 0x04);
        // Malformed: an unknown kind byte, a truncated name, a name that is no group, `0x05` with no acceptance.
        let st = AcceptorSlot { promised: 5, promised_to: Some(2), accepted: Some((4, Accepted::DigestOnly([7; 32]))), groups: Vec::new(), made_in: MadeIn::Group(Arc::from("new")) };
        let good = encode_acceptor(&st).to_vec();
        let kind_at = ACCEPTOR_RECORD_LEN + 2;
        assert_eq!((good[kind_at], good.len()), (1, kind_at + 3 + 3));
        let mut bad = good.clone(); bad[kind_at] = 2;
        assert!(decode_acceptor(&bad).is_none());
        assert!(decode_acceptor(&good[..good.len() - 1]).is_none(), "a truncated name is no record");
        let mut slash = good.clone(); slash[kind_at + 3] = b'/';
        assert!(decode_acceptor(&slash).is_none());
        let mut none = good.clone(); none[18] = 0;
        assert!(decode_acceptor(&none).is_none(), "0x05 without an acceptance is no record");
    }

    /// **After a restart a `0x05` record still refuses, and still says where its acceptance was made** (CR30). An
    /// acceptance over the record's value cap comes back by digest only, with its group: it refuses another value at
    /// its ballot, and a prepare is answered with the acceptance **as it is held** and its group, granted or refused —
    /// the acceptor hides nothing; the carrier decides ([`carry_hears`]). A promise keeps both. A record of the older
    /// shape comes back with the group unknown.
    #[test]
    fn a_restarted_acceptor_keeps_the_group_and_reports_it() {
        let slot: Arc<str> = Arc::from("work/x");
        let big = Bytes::from(vec![7u8; ACCEPTOR_RECORD_VALUE_CAP + 1]);
        let old = MadeIn::Group(Arc::from("old"));
        let live: AcceptorMemory = papaya::HashMap::new();
        assert!(claim(&live, &slot, 4, Accepted::Full(big), 1, 0, old.clone()));
        let held = live.pin().get(&slot).cloned().unwrap();
        let back = decode_acceptor(&encode_acceptor(&held)).expect("record");
        assert!(matches!(back.accepted, Some((4, Accepted::DigestOnly(_)))) && back.made_in == old);
        let restarted: AcceptorMemory = papaya::HashMap::new();
        restarted.pin().insert(Arc::clone(&slot), back);
        assert!(!claim_vote(&restarted, &slot, 4, &Bytes::from_static(b"other"), 1, 0), "another value at the ballot is refused");
        let (granted, made_in) = prepare_slot_tagged(&restarted, &slot, 5, 9, 0);
        assert!(matches!(granted, PrepareOutcome::Promised(Some((4, Accepted::DigestOnly(_))))) && made_in == old);
        assert_eq!(restarted.pin().get(&slot).map(|s| (s.promised, s.made_in.clone())), Some((5, old.clone())),
            "a promise keeps the acceptance and its group");
        let (refused, made_in) = prepare_slot_tagged(&restarted, &slot, 4, 9, 0);
        assert!(matches!(refused, PrepareOutcome::Refused { promised: 5, accepted: Some((4, _)) }) && made_in == old);
        assert!(matches!(prepare_slot(&restarted, &slot, 6, 9, 0), PrepareOutcome::Promised(Some((4, _)))), "the untagged form reports the same");
        // The older shape: the group is unknown after the restart.
        let unrecorded = decode_acceptor(&encode_acceptor(&AcceptorSlot { made_in: MadeIn::Unknown, ..held })).expect("record");
        assert_eq!(unrecorded.made_in, MadeIn::Unknown);
    }

    /// **What a carry hears** ([`carry_hears`], CR30). Every report's group named: only those made in the successor —
    /// whatever their ballots, since two groups' ballots do not compare. Any report of unknown group, or made
    /// outside every group: all of them, as before 2.41.0 — hearing a part would be worse than hearing all (#787's
    /// review, F1: the recorded copy of the chosen value set aside, the unrecorded outvoted one heard).
    #[test]
    fn a_carry_hears_the_successors_acceptances_only_when_every_report_names_its_group() {
        let (v0, v1) = (Bytes::from_static(b"v0"), Bytes::from_static(b"v1"));
        let report = |b: u64, v: &Bytes| -> AcceptReport { (b, value_digest(v), Some(v.clone())) };
        let (old, new) = (MadeIn::Group(Arc::from("old")), MadeIn::Group(Arc::from("new")));
        let mine = Bytes::from_static(b"carried");
        let lineage: Vec<Arc<str>> = vec![Arc::from("new"), Arc::from("old"), Arc::from("older")];
        // All named, none the successor's: nothing is heard, so the carried value is kept — the model's trace.
        assert!(carry_hears(vec![report(1, &v1)], std::slice::from_ref(&old), "new", &lineage).is_empty());
        assert_eq!(choose_after_prepare(&mine, &carry_hears(vec![report(1, &v1)], std::slice::from_ref(&old), "new", &lineage)), Phase1Choice::Keep);
        // All named: the successor's lower acceptance is heard, the predecessor's higher one is not — the re-carry.
        let heard = carry_hears(vec![report(3, &v0), report(7, &v1)], &[new.clone(), old.clone()], "new", &lineage);
        assert_eq!(choose_after_prepare(&mine, &heard), Phase1Choice::Adopt(3, v0.clone()));
        // One unknown beside a recorded copy of the chosen value: everything is heard, and the highest wins (F1).
        let heard = carry_hears(vec![report(2, &v0), report(1, &v1)], &[old.clone(), MadeIn::Unknown], "new", &lineage);
        assert_eq!(choose_after_prepare(&mine, &heard), Phase1Choice::Adopt(2, v0.clone()), "as before 2.41.0, not worse");
        // An acceptance made outside every group may have replaced one made in the successor: everything is heard.
        let heard = carry_hears(vec![report(9, &v0), report(1, &v1)], &[MadeIn::NoGroup, old.clone()], "new", &lineage);
        assert_eq!(heard.len(), 2);
        // So may one made on an unrelated electorate group — a non-exclusive slot may be proposed on any — while an
        // ancestor's cannot have, and is set aside like the predecessor's (the confirm round, G2).
        let unrelated = MadeIn::Group(Arc::from("elsewhere"));
        assert_eq!(carry_hears(vec![report(9, &v0), report(1, &v1)], &[unrelated, old.clone()], "new", &lineage).len(), 2);
        let older = MadeIn::Group(Arc::from("older"));
        assert_eq!(carry_hears(vec![report(3, &v0), report(1, &v1)], &[new.clone(), older], "new", &lineage), vec![report(3, &v0)]);
        assert_eq!(carry_hears(vec![report(1, &v1)], std::slice::from_ref(&old), "new", &[]).len(), 1, "a lineage that does not name old hears it");
        // A report known only by digest is heard or not by the same rule, and blocks only when heard.
        let digest_only: AcceptReport = (5, value_digest(&v1), None);
        assert_eq!(choose_after_prepare(&mine, &carry_hears(vec![digest_only.clone()], std::slice::from_ref(&old), "new", &lineage)), Phase1Choice::Keep);
        assert_eq!(choose_after_prepare(&mine, &carry_hears(vec![digest_only.clone()], std::slice::from_ref(&new), "new", &lineage)), Phase1Choice::Blocked);
        assert_eq!(choose_after_prepare(&mine, &carry_hears(vec![digest_only], &[MadeIn::Unknown], "new", &lineage)), Phase1Choice::Blocked);
        // No report: nothing to hear. A length mismatch (never built by the engine) hears everything.
        assert!(carry_hears(Vec::new(), &[], "new", &lineage).is_empty());
        assert_eq!(carry_hears(vec![report(1, &v1)], &[], "new", &lineage).len(), 1);
        // The tagged answer round-trips.
        let ack = ConsensusMsg::PrepareAckTagged {
            slot: Arc::from("work/x"), ballot: 3, voter: NodeId::new("127.0.0.1", 1).unwrap(), accepted_ballot: 1,
            accepted_digest: Some(value_digest(&v1)), accepted: Some(v1.clone()), accepted_is_envelope: true,
            committed_digest: None, made_in: old.clone(),
            asked_by: 1,
        };
        match decode_consensus_msg(&encode_consensus_msg(&ack)) {
            Some(ConsensusMsg::PrepareAckTagged { ballot: 3, accepted_ballot: 1, made_in, .. }) => assert_eq!(made_in, old),
            other => panic!("{other:?}"),
        }
    }

    /// **The phase-1 rule**: the highest acceptance among the promisers decides; a value whose
    /// bytes do not match its digest is ignored; an acceptance known only by digest blocks a
    /// different value but not the same one.
    #[test]
    fn the_phase1_rule_carries_the_highest_acceptance() {
        let mine = Bytes::from_static(b"mine");
        let a = Bytes::from_static(b"a");
        let b = Bytes::from_static(b"b");
        assert_eq!(choose_after_prepare(&mine, &[]), Phase1Choice::Keep);
        assert_eq!(
            choose_after_prepare(&mine, &[(2, value_digest(&a), Some(a.clone())), (5, value_digest(&b), Some(b.clone()))]),
            Phase1Choice::Adopt(5, b.clone()),
        );
        assert_eq!(choose_after_prepare(&mine, &[(5, value_digest(&b), None)]), Phase1Choice::Blocked,
                   "a value known only by digest must not be overwritten");
        assert_eq!(choose_after_prepare(&b, &[(5, value_digest(&b), None)]), Phase1Choice::Keep,
                   "but the proposer may carry it when it is its own");
        assert_eq!(choose_after_prepare(&mine, &[(5, value_digest(&b), None), (5, value_digest(&b), Some(b.clone()))]),
                   Phase1Choice::Adopt(5, b.clone()), "one promiser with the bytes is enough");
        assert_eq!(choose_after_prepare(&mine, &[(5, value_digest(&b), Some(a))]), Phase1Choice::Blocked,
                   "bytes that do not match their digest are not adopted");
    }

    /// The record carries the value when it fits, so a restarted acceptor can still hand it to a
    /// proposer — and bytes that do not match the digest are no record, not a guess.
    #[test]
    fn the_promise_record_carries_the_value() {
        let v = Bytes::from_static(b"the-value");
        let st = AcceptorSlot { promised: 3, promised_to: Some(1), accepted: Some((3, Accepted::Full(v.clone()))), groups: Vec::new(), made_in: crate::consensus::MadeIn::Unknown };
        let rec = encode_acceptor(&st);
        let back = decode_acceptor(&rec).expect("round trip");
        assert_eq!(back.accepted.and_then(|(_, a)| a.value()), Some(v), "a restart keeps the bytes");
        let mut bad = rec.to_vec();
        let last = bad.len() - 1;
        bad[last] ^= 1;
        assert!(decode_acceptor(&bad).is_none(), "bytes that contradict the digest are no record");
        let none = AcceptorSlot { promised: 3, promised_to: Some(1), accepted: None, groups: Vec::new(), made_in: crate::consensus::MadeIn::Unknown };
        let mut trailing = encode_acceptor(&none).to_vec();
        trailing.push(7);
        assert!(decode_acceptor(&trailing).is_none(), "a value with no acceptance is incoherent");
    }

    /// **A delayed lower-ballot proposal cannot commit a second value** (the 2026-10-08 review's
    /// HIGH-1). D promised ballot 1 by `{4,0,1}` and sent `Propose(1, v0)`, which is delayed; A then
    /// chose `v1` at ballot 2 with `{3,1,2}` and committed. The listener used to **erase** an
    /// acceptor's memory on COMMIT, promises included, so the delayed proposal found `{0,1,2}`
    /// forgetful and assembled a quorum — seen failing on the erasing code (D held four votes for
    /// `v0`). Now nothing is erased: 1 and 2 still hold their promise at 2, and once an acceptor
    /// knows the slot was decided at 2, ballot 1 is below its floor.
    #[test]
    fn a_delayed_lower_proposal_cannot_commit_a_second_value() {
        let slot: Arc<str> = Arc::from("s");
        let acc: Vec<AcceptorMemory> = (0..5).map(|_| AcceptorMemory::new()).collect();
        let (v0, v1) = (Bytes::from_static(b"v0"), Bytes::from_static(b"v1"));
        const D: u64 = 4;
        const A: u64 = 3;
        for i in [4usize, 0, 1] { assert!(matches!(prepare_slot(&acc[i], &slot, 1, D, 0), PrepareOutcome::Promised(None))); }
        assert!(claim_vote(&acc[4], &slot, 1, &v0, D, 0));
        for i in [3usize, 1, 2] { assert!(matches!(prepare_slot(&acc[i], &slot, 2, A, 0), PrepareOutcome::Promised(None))); }
        assert_eq!([3usize, 1, 2].iter().filter(|&&i| claim_vote(&acc[i], &slot, 2, &v1, A, 0)).count(), 3);
        // The COMMIT reaches 0, 1, 2 — which now record the floor and keep their memory.
        let unaware = [0usize, 1, 2].iter().filter(|&&i| claim_vote(&acc[i], &slot, 1, &v0, D, 0)).count();
        assert!(1 + unaware < 3, "even without the floor, kept promises refuse it ({} votes)", 1 + unaware);
        let aware = [0usize, 1, 2].iter().filter(|&&i| claim_vote(&acc[i], &slot, 1, &v0, D, 2)).count();
        assert_eq!(aware, 0, "below the decided ballot, nothing is accepted");
    }

    /// The decided ballot is a floor for both phases: a prepare or accept at or below it is
    /// refused, and the refusal names at least the floor so the proposer moves above it.
    #[test]
    fn the_decided_ballot_is_a_floor() {
        let m = AcceptorMemory::new();
        let slot: Arc<str> = Arc::from("s");
        let v = Bytes::from_static(b"v");
        assert!(matches!(prepare_slot(&m, &slot, 4, 1, 4), PrepareOutcome::Refused { promised: 4, .. }));
        assert!(!claim_vote(&m, &slot, 3, &v, 1, 4));
        assert!(matches!(prepare_slot(&m, &slot, 5, 1, 4), PrepareOutcome::Promised(None)));
        assert!(claim_vote(&m, &slot, 5, &v, 1, 4));
    }

    /// The floor tripwire's bound: past the margin above what was observed, and only there.
    #[test]
    fn an_implausible_floor_is_one_past_the_margin() {
        assert!(!decided_floor_is_implausible(5, 0), "a node that missed a few attempts");
        assert!(!decided_floor_is_implausible(DECIDED_FLOOR_ANOMALY_MARGIN, 0));
        assert!(decided_floor_is_implausible(DECIDED_FLOOR_ANOMALY_MARGIN + 1, 0));
        assert!(decided_floor_is_implausible(u64::MAX, 7), "the forgery that exhausts the ballot space");
        assert!(!decided_floor_is_implausible(u64::MAX, u64::MAX - 1), "observed ballots reached it");
        assert!(!decided_floor_is_implausible(3, 10), "a floor below what was observed");
    }

    /// Two digests at the top ballot means *one value per ballot* did not hold (a proposer older
    /// than 2.30.0): adopting either could overwrite the chosen one, so the rule refuses.
    #[test]
    fn two_values_at_one_ballot_block_the_proposer() {
        let (a, b) = (Bytes::from_static(b"a"), Bytes::from_static(b"b"));
        assert_eq!(
            choose_after_prepare(&Bytes::from_static(b"mine"), &[
                (4, value_digest(&a), Some(a.clone())), (4, value_digest(&b), Some(b.clone())),
            ]),
            Phase1Choice::Blocked,
        );
    }

    /// **A floor learned before its commit must not hide the commit** (second review, M1). B has
    /// `decided = 5` but not yet the committed key; acceptor C reports `(5, v1)`. Setting it aside
    /// would let B keep its own value and commit a second one; B must adopt `v1` instead. Only
    /// when the decision is visibly over — expired or released — is the old acceptance set aside.
    #[test]
    fn a_floor_without_its_commit_sets_nothing_aside() {
        let v1 = Bytes::from_static(b"v1");
        let mine = Bytes::from_static(b"mine");
        let mut reports = vec![(5, value_digest(&v1), Some(v1.clone()))];
        set_aside_finished(&mut reports, 5, false, 0);
        assert_eq!(choose_after_prepare(&mine, &reports), Phase1Choice::Adopt(5, v1.clone()),
                   "a decision not seen to be over still binds the proposer");
        set_aside_finished(&mut reports, 5, true, 0);
        assert_eq!(choose_after_prepare(&mine, &reports), Phase1Choice::Keep,
                   "a decision seen to be over does not");
    }

    /// **D1 and the review of `ee3d9e4b`, finding 2: the renewal rule, both directions.** A renewal keeps
    /// its own envelope only when the highest report is its own lineage; with its lineage reported
    /// **below** a foreign acceptance it adopts the foreign one.
    #[test]
    fn a_renewal_keeps_its_lineage_only_when_it_is_the_top_report() {
        use crate::consensus_life::{Envelope, Term};
        let me = NodeId::new("127.0.0.1", 9).unwrap();
        let other = NodeId::new("127.0.0.1", 8).unwrap();
        let own = Envelope::new("s", Bytes::from_static(b"L"), Term::Lease { ms: 1, expires_at_ms: 9 }, 4, me.clone(), 1).encode();
        let renewal = Envelope::new("s", Bytes::from_static(b"L"), Term::Lease { ms: 1, expires_at_ms: 99 }, 4, me.clone(), 2);
        let w = Envelope::new("s", Bytes::from_static(b"W"), Term::Lease { ms: 1, expires_at_ms: 9 }, 6, other, 1).encode();
        let carry = Carry { own: renewal.clone(), renewing: Some(4), legacy_term: Term::Lease { ms: 1, expires_at_ms: 9 } };
        let current = renewal.encode();
        let lower_own = vec![(4, value_digest(&own), Some(own.clone())), (6, value_digest(&w), Some(w.clone()))];
        assert_eq!(phase1_choice(&current, &lower_own, &carry), Phase1Choice::Adopt(6, w.clone()),
            "a renewal whose lineage is below a foreign acceptance must adopt it");
        let top_own = vec![(6, value_digest(&w), Some(w)), (8, value_digest(&own), Some(own))];
        assert_eq!(phase1_choice(&current, &top_own, &carry), Phase1Choice::Keep,
            "a renewal whose lineage is the top report keeps its own envelope");
    }

    /// Row A, K1/K2: an ended decision's acceptances are set aside by the ballot its lifecycle
    /// record carries, with neither the floor nor the committed entry in view.
    #[test]
    fn an_ended_decision_sets_its_acceptances_aside_without_floor_or_entry() {
        let v1 = Bytes::from_static(b"v1");
        let v2 = Bytes::from_static(b"v2");
        let mine = Bytes::from_static(b"mine");
        let mut reports = vec![(5, value_digest(&v1), Some(v1.clone())), (7, value_digest(&v2), Some(v2.clone()))];
        set_aside_finished(&mut reports, 0, false, 5);
        assert_eq!(choose_after_prepare(&mine, &reports), Phase1Choice::Adopt(7, v2),
                   "a later acceptance still binds; the ended one does not");
        let mut reports = vec![(5, value_digest(&v1), Some(v1))];
        set_aside_finished(&mut reports, 0, false, 5);
        assert_eq!(choose_after_prepare(&mine, &reports), Phase1Choice::Keep);
    }

    /// A commit of an adopted value is the slot's decision, not the caller's (second review, M3).
    #[test]
    fn a_commit_of_an_adopted_value_reports_superseded() {
        let mine = Bytes::from_static(b"mine");
        let theirs = Bytes::from_static(b"theirs");
        let committed = |v: &Bytes| Ok(crate::CommitReceipt::new(Arc::from("s"), v.clone(), 4, crate::LocalDurability::OnDisk));
        assert!(matches!(own_or_superseded(committed(&theirs), &mine), Err(ConsensusResult::Superseded { ballot: 4, .. })));
        assert_eq!(own_or_superseded(committed(&mine), &mine).expect("its own value").local_durability, crate::LocalDurability::OnDisk);
    }

    /// **A promise shortfall is not counted as a partition** (doc-coverage run 22, code gap 3). A
    /// proposer whose prepare phase never gathers a quorum retries before any vote is asked for, so it used to time out as `no_voters`,
    /// which the runbook reads as a partition.
    #[test]
    fn a_promise_shortfall_has_its_own_timeout_reason() {
        // Nobody else answered the prepare: a partition.
        assert_eq!(timeout_reason(LastAttempt::Prepare { others: 0 }, 0), "no_voters");
        // Some promised, too few.
        assert_eq!(timeout_reason(LastAttempt::Prepare { others: 1 }, 0), "promise_short");
        assert_eq!(timeout_reason(LastAttempt::Contended, 0), "contended");
        assert_eq!(timeout_reason(LastAttempt::Blocked, 0), "blocked");
        assert_eq!(timeout_reason(LastAttempt::Vote, 0), "no_voters");
        assert_eq!(timeout_reason(LastAttempt::Vote, 2), "quorum_short");
    }

    /// **A cross-group retry counts its voters afresh** (the review of #579). The per-group tally
    /// cleared its count each attempt but kept the set of voters seen, so a voter from ballot 1 never
    /// counted again — a retry whose voters had all voted before could not reach quorum.
    #[test]
    fn a_cross_group_retry_counts_its_voters_afresh() {
        let v = NodeId::new("127.0.0.1", 9001).unwrap();
        let mut gs = CrossState {
            members: [v.clone()].into_iter().collect(), quorum_frac: 1.0, accepts: 0, seen: Default::default(),
        };
        gs.count(&v);
        gs.count(&v);
        assert_eq!(gs.accepts, 1, "a re-delivered vote counts once");
        gs.begin_attempt();
        gs.count(&v);
        assert_eq!(gs.accepts, 1, "the next ballot's vote from the same voter counts");
    }

    #[test]
    fn prepare_messages_are_bound_to_their_signer() {
        let a = id(1);
        let b = id(2);
        let prep = ConsensusMsg::PrepareTerm { slot: "s".into(), ballot: 1, proposer: b.clone() };
        assert!(signer_authorized(&prep, &b));
        assert!(!signer_authorized(&prep, &a), "a node may not prepare as another identity");
        let ack = ConsensusMsg::PrepareAckTerm {
            slot: "s".into(), ballot: 1, voter: b.clone(), accepted_ballot: 0,
            accepted_digest: None, accepted: None, accepted_is_envelope: false, committed_digest: None,
            asked_by: 1, at_ms: 0,
        };
        assert!(signer_authorized(&ack, &b));
        assert!(!signer_authorized(&ack, &a), "one key must not promise for another node");
    }

    // ── F2: acceptor must not equivocate at the same ballot (audit 2026-07-15 pass 2) ──
    #[test]
    fn regression_voter_never_accepts_two_values_at_one_ballot() {
        // Digests, since 2026-09-24: the rule is the same, but it is now asked of a digest so a
        // record recovered after a restart — which holds no value — answers it identically.
        let a = value_digest(&Bytes::from_static(b"A"));
        let b = value_digest(&Bytes::from_static(b"B"));
        // Never voted this slot (prior None): any ballot >= 0 is votable.
        assert!(may_cast_vote_digest(0, None, 1, a));
        // Voted A at ballot 1. A second ballot-1 proposal for a DIFFERENT value B must be refused.
        assert!(!may_cast_vote_digest(1, Some(a), 1, b), "equivocation at the same ballot must be refused");
        // Re-voting for the SAME value at the same ballot is idempotent and allowed.
        assert!(may_cast_vote_digest(1, Some(a), 1, a));
        // A strictly higher ballot supersedes — vote for whatever value it carries.
        assert!(may_cast_vote_digest(1, Some(a), 2, b));
        // A stale (lower) ballot is never votable.
        assert!(!may_cast_vote_digest(2, Some(a), 1, a));
    }
}

#[cfg(test)]
mod electorate_filter_tests {
    use super::*;

    /// P2's tension (b): an electorate group's roster is the vote filter, and a declared trust slice
    /// only narrows it — a voter outside the roster never counts, whatever a slice says.
    #[test]
    fn the_roster_is_the_vote_filter_and_a_trust_slice_only_narrows_it() {
        let set = |v: &[u64]| v.iter().copied().collect::<AHashSet<u64>>();
        assert_eq!(electorate_vote_filter(None, None), None, "no electorate, no slice: no filter");
        assert_eq!(electorate_vote_filter(Some(set(&[1, 9])), None), Some(set(&[1, 9])), "a slice alone, as before");
        assert_eq!(electorate_vote_filter(None, Some(set(&[1, 2, 3]))), Some(set(&[1, 2, 3])));
        assert_eq!(electorate_vote_filter(Some(set(&[1, 9])), Some(set(&[1, 2, 3]))), Some(set(&[1])),
            "9 is in the slice but not the electorate: it does not count");
    }
}

#[cfg(all(test, feature = "consensus"))]
mod rev787 {
    use super::*;

    /// 2.40.0's `encode_acceptor`, verbatim from tag v2.40.0.
    fn encode_acceptor_2_40(state: &AcceptorSlot) -> Bytes {
        let mut v = Vec::with_capacity(ACCEPTOR_RECORD_LEN + 1);
        let envelope = matches!(&state.accepted, Some((_, Accepted::Envelope(_))));
        let tagged = !state.groups.is_empty();
        v.push(if tagged { 0x04 } else if envelope { 0x03 } else { 0x02 });
        v.extend_from_slice(&state.promised.to_le_bytes());
        v.push(u8::from(state.promised_to.is_some()));
        v.extend_from_slice(&state.promised_to.unwrap_or(0).to_le_bytes());
        v.push(u8::from(state.accepted.is_some()));
        let (ab, d) = state.accepted.as_ref().map(|(b, a)| (*b, a.digest())).unwrap_or((0, [0u8; 32]));
        v.extend_from_slice(&ab.to_le_bytes());
        v.extend_from_slice(&d);
        if tagged {
            v.push(u8::from(envelope));
            let groups: Vec<&Arc<str>> = state.groups.iter().take(usize::from(u8::MAX)).collect();
            v.push(groups.len() as u8);
            for g in groups {
                let name = g.as_bytes();
                let len = name.len().min(usize::from(u16::MAX));
                v.extend_from_slice(&(len as u16).to_le_bytes());
                v.extend_from_slice(&name[..len]);
            }
        } else if envelope {
            v.push(1);
        }
        if let Some((_, Accepted::Full(value) | Accepted::Envelope(value))) = &state.accepted
            && value.len() <= ACCEPTOR_RECORD_VALUE_CAP {
                v.extend_from_slice(value);
            }
        Bytes::from(v)
    }

    /// rev787 R4 — with no group recorded the encoder's output is 2.40.0's, byte for byte, over every shape.
    #[test]
    fn rev787_an_unrecorded_acceptance_encodes_as_2_40_did_byte_for_byte() {
        let env = crate::consensus_life::Envelope::new(
            "work/x", Bytes::from_static(b"v"), crate::consensus_life::Term::Permanent, 4, NodeId::new("127.0.0.1", 1).unwrap(), 9,
        ).encode();
        let big = Bytes::from(vec![7u8; ACCEPTOR_RECORD_VALUE_CAP + 1]);
        let mut n = 0;
        for groups in [Vec::new(), vec![Arc::<str>::from("new")], vec![Arc::<str>::from("new"), Arc::<str>::from("old")]] {
            for promised_to in [None, Some(2u64), Some(FLOOR_SENTINEL)] {
                for accepted in [None, Some(Accepted::Envelope(env.clone())), Some(Accepted::Full(Bytes::from_static(b"raw"))),
                    Some(Accepted::Full(big.clone())), Some(Accepted::DigestOnly([7; 32]))] {
                    let st = AcceptorSlot { promised: 5, promised_to, accepted: accepted.map(|a| (4, a)), groups: groups.clone(), made_in: MadeIn::Unknown };
                    assert_eq!(encode_acceptor(&st), encode_acceptor_2_40(&st), "{st:?}");
                    // A promise alone never records a group, whatever memory says.
                    if st.accepted.is_none() {
                        let labelled = AcceptorSlot { made_in: MadeIn::Group(Arc::from("new")), ..st.clone() };
                        assert_eq!(encode_acceptor(&labelled), encode_acceptor_2_40(&st));
                    }
                    n += 1;
                }
            }
        }
        assert_eq!(n, 45);
    }
}
