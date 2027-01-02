//! What an operator sees: one structure for the API, the gateway's routes and the advertisement.

use super::claim::Stand;
use crate::NodeId;
use crate::election::RivalStats;
use crate::item_ledger::ItemId;

#[derive(Clone, Debug, PartialEq)]
#[non_exhaustive]
pub struct Status {
    pub stand: Stand,
    /// On the machine's clock, as [`Here::now_ms`](super::Here::now_ms).
    pub since_ms: u64,
    /// Filling: when it serves whoever is missing. It moves on while one of the missing makes its pass.
    pub limit_at_ms: Option<u64>,
    /// Filling: the mirrors it waits for. **Serving: the mirrors that have not compared with it yet**, so it may lack what
    /// they hold.
    pub waiting_for: Vec<NodeId>,
    /// What those say they hold together.
    pub expected: u64,
    pub held: u64,
    pub done_runs: u64,
    pub follows: Option<NodeId>,
    pub giving_way_to: Option<NodeId>,
    /// A pass gets no answer here though it asks for one item at a time.
    pub stuck_at: Option<ItemId>,
    pub behind: Vec<Behind>,
    /// This node is configured to serve, found another that does, and mirrors it. Stop that one to move the role.
    pub configured_as_mirror: bool,
    /// Part of the history was lost with this file, and nothing has made up for it.
    pub incomplete: Option<String>,
    /// Its log was damaged, and it sees no node that lost nothing and holds something: such a one would serve, and this one
    /// follow it. Start one, or accept the loss (`RoleConfig::accept_incomplete`).
    pub needs_a_whole_store: bool,
    /// Serving: these nodes came back with a damaged log, and may have served before. **They may have lost their last changes:** work
    /// that was accepted, and completions, so that some items may be offered again. Nobody can say whether there were any. One that
    /// was this node's mirror, and had given it all it had, is not among them, even if it served since on the far side of a cut.
    pub lost_at: Vec<NodeId>,
    pub log_accepts: bool,
    /// What this node writes is stamped this many milliseconds ahead of that store (the clocks can be one drift bound further apart), which may refuse it and not see this one: it does not serve while
    /// that one can. One of the two clocks is wrong.
    pub ahead_of: Option<(NodeId, u64)>,
    /// This node does not find its own advertisement: it cannot tell "nobody is there" from "I see nobody", and takes no role
    /// until it can. One that serves goes on.
    pub blind: bool,
    pub rivals: RivalStats,
    pub counters: Counters,
}

/// A mirror that could not be kept in step: more changed than its link carries.
#[derive(Clone, Debug, PartialEq, Eq)]
#[non_exhaustive]
pub struct Behind {
    pub node: NodeId,
    /// Looks since its list was last given up.
    pub looks: u64,
    pub lists_dropped: u64,
    /// Ids on its present list.
    pub waiting: u64,
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
#[non_exhaustive]
pub struct Counters {
    pub fills: u64,
    pub fill_limit_reached: u64,
    /// It served, and had not looked for so long that its mirror may serve: it asked before it went on.
    pub woke_late: u64,
    pub promoted: u64,
    pub gave_way: u64,
    /// Of those, to another configured primary: a fault of the configuration.
    pub gave_way_configured: u64,
    pub configured_as_mirror: u64,
    /// Its log refused changes or its clock was ahead, and a mirror took over.
    pub stepped_down: u64,
    pub lists_dropped: u64,
    pub blind: u64,
    /// In this node's passes: completions it refused, and that the other store refused.
    pub completions_refused_here: u64,
    pub completions_refused_there: u64,
}

/// For the log, each once an episode.
#[derive(Clone, Debug, PartialEq, Eq)]
#[non_exhaustive]
pub enum Warning {
    /// It serves, and these may hold what it lacks.
    FillLimit { missing: Vec<NodeId> },
    Rivals { others: Vec<NodeId> },
    GaveWay { to: NodeId },
    /// Two nodes of one namespace are configured as its primary.
    TwoConfigured { other: NodeId },
    ConfiguredAsMirror { of: NodeId },
    Behind { node: NodeId },
    /// It serves, and this node may have lost its last changes, which nobody can make up for. See [`Status::lost_at`].
    Lost { at: NodeId },
    /// Its log refuses changes or its clock is ahead, and this mirror has all it holds.
    SteppedDown { for_node: NodeId },
    /// Its node's stamps are this far ahead of that store's. See [`Status::ahead_of`].
    ClockAhead { of: NodeId, by_ms: u64 },
    /// It does not find its own advertisement in what it reads. Not the same as being alone.
    Blind,
    /// The policy `{namespace}/{name}.store` asks for a role that this node does not have: no other node asks its store or follows it.
    MayNotServe,
    /// A policy on a name that Mycelium 2.x advertised, which says nothing here: set it on `{namespace}/{name}.store`.
    OldPolicy { on: String },
}
