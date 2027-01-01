//! Ring election — **who holds a single-writer role**, computed identically by every node.
//!
//! Every single-writer ring in this substrate (the tuple space's primary, the blackboard's primary,
//! the wiki's curator) picks its holder the same way: each node resolves the live candidates and
//! applies a **pure, total ordering** to them. Nothing is assigned; the answer is *derived*, which
//! is what lets it be **checked rather than trusted** and why there is no election coordinator.
//!
//! # Why the ordering changed
//!
//! The original ordering was *lowest node id wins*. It is correct, and for one ring it is fine. The
//! problem is only visible **across** rings: the same rule over the same candidates returns the same
//! winner, so a fleet where every node runs every companion puts **every single-writer job on one
//! node** — a coordinator nobody declared, whose loss moves every role at once, as a block, to the
//! next lowest id. Nothing prevented it and, until P10, nothing detected it either
//! (`docs/design/legible-emergence-taxonomy.md`).
//!
//! [`Rule::Rendezvous`] hashes the **ring's own name** into the ordering, so different rings order
//! the same candidates differently and the winners spread. This is rendezvous (highest-random-weight)
//! selection, and it keeps every property the old rule had: pure, total, deterministic, computable
//! by every node from data it already holds.
//!
//! **It is a spread, not a bound.** With three rings over three nodes there is still roughly an 11%
//! chance one node wins all three, and a ~78% chance somebody holds two. Concentration becomes
//! unlikely rather than impossible, which is exactly why P10 stays: mitigate the cause, *and* keep
//! the ability to see the residue.
//!
//! # The rollout problem, and how it is solved here
//!
//! Changing an election rule is not like changing an implementation detail. The companions' safety
//! rests on **every node computing the same answer** — the wiki's split-brain sentinel says so in as
//! many words: *"the lowest always sees itself as lowest and stays; every other steps down."* Deploy
//! a new rule node-by-node and, mid-rollout, an old node and a new one each believe they should hold
//! the role, and **neither resigns**: a stable two-holder state lasting as long as the rollout.
//!
//! So the rule is **negotiated from the candidate set itself**. Each candidate advertises the
//! highest rule it can compute as a capability attribute ([`RULE_ATTR`]); every elector uses
//! [`negotiated`], the **minimum across live candidates**. A candidate advertising nothing is an old
//! node and pins the ring to [`Rule::LowestId`]. No flag day, no operator step: the ring flips by
//! itself once the last old candidate is gone.
//!
//! **What this does not eliminate**, stated because it would be easy to imply otherwise: nodes see
//! the candidate set converge at slightly different moments, so there is a window in which one node
//! still sees an old candidate and another does not, and they compute different rules. That window
//! is bounded by *capability convergence* — seconds — rather than by the rollout, and it is the same
//! transient the sentinel already exists to resolve (it re-evaluates every tick, and as views
//! converge the rule converges, and then the holders do). A flag day's window is hours.

use crate::capability::{CapValue, Capability};
use crate::node_id::NodeId;

/// The capability attribute a candidate advertises to say which election rules it can compute.
///
/// An integer: the **highest** [`Rule`] this node understands. Absent means a node predating
/// negotiation, which is treated as [`Rule::LowestId`] — the only rule it can be relied on to agree
/// with.
pub const RULE_ATTR: &str = "election_rule";

/// How a ring orders its candidates. Ordered by version: `negotiated` takes the minimum.
#[derive(Copy, Clone, Debug, PartialEq, Eq, PartialOrd, Ord)]
#[non_exhaustive]
pub enum Rule {
    /// Lowest node id wins. The original rule; kept because a mixed fleet must still agree, and
    /// because it is the only rule a node predating negotiation can compute.
    LowestId = 1,
    /// Lowest `hash(ring, node)` wins — rendezvous selection, so different rings pick different
    /// winners from the same candidates.
    Rendezvous = 2,
}

impl Rule {
    /// The wire/attribute form.
    pub fn as_u64(self) -> u64 {
        self as u64
    }

    /// Parse an advertised value. Anything unrecognised — a future rule this node cannot compute,
    /// or a malformed attribute — reads as [`Rule::LowestId`], which is the **fail-safe** direction:
    /// a node must never claim to agree with an ordering it does not implement.
    pub fn from_advertised(v: u64) -> Rule {
        match v {
            n if n >= 2 => Rule::Rendezvous,
            _ => Rule::LowestId,
        }
    }

    /// The highest rule this build can compute — what a candidate advertises.
    pub const CURRENT: Rule = Rule::Rendezvous;
}

/// FNV-1a over `ring`, a separator, and `node` — the rendezvous weight.
///
/// Written out rather than taken from a library because this value must be **identical on every
/// node, in every build, forever**: a hasher with a per-process seed (`DefaultHasher`) would make
/// each node compute a different winner, which is the one thing an election must never do. FNV-1a
/// is specified by these four lines, so agreement does not depend on a dependency's version.
///
/// **Not a security primitive.** A node that could choose its own id could grind for a low weight
/// on a chosen ring. That was already true, and more cheaply, under *lowest id wins* — where the
/// attack is "pick a low address" and wins **every** ring at once, rather than one ring per grind.
fn weight(ring: &str, node: &NodeId) -> u64 {
    const OFFSET: u64 = 0xcbf2_9ce4_8422_2325;
    const PRIME: u64 = 0x1000_0000_01b3;
    let mut h = OFFSET;
    let mut eat = |bytes: &[u8]| {
        for b in bytes {
            h ^= *b as u64;
            h = h.wrapping_mul(PRIME);
        }
    };
    eat(ring.as_bytes());
    eat(&[0]); // separator: "ab"+"c" must not hash as "a"+"bc"
    eat(node.to_string().as_bytes());
    h
}

/// The rule a ring uses **right now**: the minimum any live candidate can compute.
///
/// The minimum, not the maximum, because agreement is the property that matters — a ring is only as
/// new as its oldest member. A candidate with no [`RULE_ATTR`] is an old node and pins the ring to
/// [`Rule::LowestId`].
///
/// An **empty** candidate set returns [`Rule::CURRENT`]: there is nobody to disagree with, and
/// returning the old rule would mean a fresh fleet started on the rule it is trying to leave.
pub fn negotiated<'a>(candidates: impl IntoIterator<Item = &'a Capability>) -> Rule {
    candidates
        .into_iter()
        .map(|cap| match cap.attributes.get(RULE_ATTR) {
            Some(CapValue::Integer(v)) if *v >= 0 => Rule::from_advertised(*v as u64),
            // Present but not an integer, or absent: an older node, or one whose advertisement we
            // cannot read. Either way we cannot rely on it computing anything but the old rule.
            _ => Rule::LowestId,
        })
        .min()
        .unwrap_or(Rule::CURRENT)
}

/// The winner of `ring` among `candidates`, under `rule`. Pure and total: every node with the same
/// candidate list and rule gets the same answer, which is the whole basis of a coordinator-free
/// election.
///
/// `ring` is the identity that makes rendezvous spread — the capability name the ring elects for
/// (`"tuple/orders.primary"`, `"wiki/council.curator"`). Two different rings **must** pass different
/// strings or they order identically and nothing is gained.
pub fn winner<'a>(ring: &str, candidates: &'a [NodeId], rule: Rule) -> Option<&'a NodeId> {
    match rule {
        Rule::LowestId => candidates.iter().min_by_key(|n| n.to_string()),
        // Ties on the weight fall back to the node id, so the ordering stays *total* — two nodes
        // whose weights collide must not leave the winner up to iteration order.
        Rule::Rendezvous => candidates.iter().min_by(|a, b| {
            weight(ring, a).cmp(&weight(ring, b)).then_with(|| a.to_string().cmp(&b.to_string()))
        }),
    }
}

/// Every candidate in `rule`'s order, the [`winner`] first — the same pure, total ordering, so every node
/// with the same candidate list ranks them identically. A band of `n` holders is the first `n`: the
/// stem provisioner sheds a surplus by it, so the nodes above a ceiling agree on **which** withdraw rather
/// than each drawing at random (where every one could withdraw at once, issue #545).
pub fn rank<'a>(ring: &str, candidates: &'a [NodeId], rule: Rule) -> Vec<&'a NodeId> {
    let mut ranked: Vec<&NodeId> = candidates.iter().collect();
    match rule {
        Rule::LowestId => ranked.sort_by_key(|n| n.to_string()),
        Rule::Rendezvous => ranked.sort_by(|a, b| {
            weight(ring, a).cmp(&weight(ring, b)).then_with(|| a.to_string().cmp(&b.to_string()))
        }),
    }
    ranked.dedup();
    ranked
}

/// [`winner`] with the rule negotiated from the resolved candidates — the form a companion calls.
pub fn elect<'a>(ring: &str, resolved: &'a [(NodeId, Capability)]) -> Option<&'a NodeId> {
    let rule = negotiated(resolved.iter().map(|(_, cap)| cap));
    let ids: Vec<NodeId> = resolved.iter().map(|(n, _)| n.clone()).collect();
    // `winner` borrows from `ids`, so map the answer back into `resolved` to return a borrow the
    // caller can keep.
    let won = winner(ring, &ids, rule)?.clone();
    resolved.iter().find(|(n, _)| *n == won).map(|(n, _)| n)
}

/// The attribute a candidate advertises so its peers know which rules it can compute. Attach it to
/// the *candidate* advertisement, not the role advertisement — the negotiation is over who might
/// win, not over who did.
pub fn rule_attribute() -> (&'static str, CapValue) {
    (RULE_ATTR, CapValue::Integer(Rule::CURRENT.as_u64() as i64))
}

/// Whether a node has anybody to hear: peers it was given, or one that has found it (issue #1176).
pub fn has_peers(agent: &crate::GossipAgent) -> bool {
    !agent.config().bootstrap_peers.is_empty() || !agent.peers().is_empty()
}

/// How long a candidate looks at its ring before it may elect itself (issue #1176): two refreshes of its advertisement,
/// at least 2 s, and at least twice the reconnect backoff when it [`has_peers`], given to it or not — a node restarted under its old address
/// is sent nothing by a peer until that peer's backoff, up to half as long again, ends. The backoff is the live one,
/// which a governor can change, and this node's own: a peer with a longer one is not covered.
pub fn settle(agent: &crate::GossipAgent, refresh: std::time::Duration) -> std::time::Duration {
    let base = (refresh * 2).max(std::time::Duration::from_secs(2));
    if !has_peers(agent) {
        return base;
    }
    let backoff = match agent.timing_tunables().1 {
        0 => agent.config().reconnect_backoff_secs,
        live => live,
    };
    base.max(std::time::Duration::from_secs(backoff * 2))
}

/// A candidate's first look at its ring: when may it act on the candidates it sees (issue #1176)?
///
/// Two candidates that elect before they see each other both win. So after its [`settle`] a candidate acts on a view that
/// held still for a whole interval, and, when it has anybody to hear, not before it has heard another node. Both waits
/// end at twice the settle: it then acts on what it sees, so neither an unreachable peer nor candidates that keep
/// arriving can leave the ring without a holder.
#[derive(Debug, Default)]
pub(crate) struct FirstLook {
    last: Option<(bool, Vec<NodeId>)>,
}

impl FirstLook {
    /// One look, an interval after the one before: `waited` since the candidacy began, the [`settle`] now in force,
    /// whether another node has been heard (`true` for a node that has nobody to hear), and the candidates now seen, in
    /// any order. `true`: act on them.
    pub fn ready(&mut self, waited: std::time::Duration, settle: std::time::Duration, heard: bool, mut candidates: Vec<NodeId>) -> bool {
        candidates.sort_by_key(|n| n.to_string());
        let view = (heard, candidates);
        let still = heard && self.last.as_ref() == Some(&view);
        self.last = Some(view);
        waited >= settle && (still || waited >= settle * 2)
    }
}

/// A node's watch on the stamp of its own advertisement (issue #1176). Stamps follow the furthest clock in the cluster, and
/// one more than three refreshes ahead of a node's wall clock does not resolve there. With no advertisement resolving,
/// every candidate looks alone and every primary looks gone, so none may elect itself or promote until the clocks agree.
#[derive(Debug, Default)]
pub struct ClockWatch {
    said: Option<u64>,
}

/// How often a node held back by a clock says so.
const CLOCK_SAID_EVERY_MS: u64 = 60_000;

impl ClockWatch {
    /// `Some` while `agent`'s own advertisement under `key` (its KV key) is stamped too far ahead of its wall clock to
    /// elect: how far, and whether to log it now, which is at once and then each minute.
    ///
    /// The bound is two refreshes, not the three at which it stops resolving. A stamp is up to one refresh old, so
    /// between three and four each advertisement resolves for part of its interval only, and two candidates can each see
    /// itself and not the other.
    pub fn look(&mut self, agent: &crate::GossipAgent, key: &str, refresh: std::time::Duration) -> Option<(std::time::Duration, bool)> {
        let stamp = agent.task_ctx.kv_state.store.pin().get(key).filter(|e| e.data.is_some()).map(|e| e.timestamp)?;
        let now = mycelium_core::sim_seam::wall_now_ms();
        let ahead = std::time::Duration::from_millis(crate::hlc::physical_ms(stamp).saturating_sub(now));
        if ahead <= refresh * 2 {
            return None;
        }
        let since = self.said.map(|at| now.abs_diff(at));
        let say = since.is_none_or(|ms| ms >= CLOCK_SAID_EVERY_MS);
        if say {
            self.said = Some(now);
        }
        Some((ahead, say))
    }
}

/// Of several holders of one ring, the one its callers use, and so the one an operator keeps: the first by the **text** of
/// its node id, which puts `10.0.0.10:7100` before `10.0.0.9:7100`.
pub fn first_by_text(holders: impl IntoIterator<Item = NodeId>) -> Option<NodeId> {
    holders.into_iter().min_by_key(|n| n.to_string())
}

/// What a holder has seen of other holders of its ring (issue #1176).
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub struct RivalStats {
    /// Other holders seen now, each alive: its advertisement was refreshed while this one watched. Above 0, the ring's
    /// work is split.
    pub rivals: u64,
    /// Times this holder began to see one. A split whose link comes and goes is more than one.
    pub detected: u64,
}

/// A holder's watch for other holders. An advertisement outlives its node by up to three refreshes, so a holder counts
/// once its advertisement was written again after the first look that saw it.
#[derive(Debug, Default)]
pub(crate) struct RivalWatch {
    /// Each other holder at the last look: how often its advertisement had been written at the first, and whether it counts.
    seen: Vec<(NodeId, u64, bool)>,
    detected: u64,
}

impl RivalWatch {
    /// One look: every other holder now resolved, with how often its advertisement has been written. Answers the
    /// holders that count from this look on.
    pub fn look(&mut self, others: Vec<(NodeId, u64)>) -> Vec<NodeId> {
        let none_before = self.rivals() == 0;
        let mut new = Vec::new();
        let mut seen = Vec::with_capacity(others.len());
        for (node, writes) in others {
            let (first, counted) = self.seen.iter().find(|(n, ..)| *n == node).map_or((writes, false), |(_, first, c)| (*first, *c));
            let counts = counted || writes != first;
            if counts && !counted {
                new.push(node.clone());
            }
            seen.push((node, first, counts));
        }
        self.seen = seen;
        self.detected += u64::from(none_before && self.rivals() > 0);
        new
    }

    fn rivals(&self) -> u64 {
        self.seen.iter().filter(|(.., counts)| *counts).count() as u64
    }

    pub fn stats(&self) -> RivalStats {
        RivalStats { rivals: self.rivals(), detected: self.detected }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn node(port: u16) -> NodeId {
        NodeId::new("127.0.0.1", port).unwrap()
    }
    fn cap_with(rule: Option<u64>) -> Capability {
        let c = Capability::new("tuple", "x.primary");
        match rule {
            Some(v) => c.with(RULE_ATTR, CapValue::Integer(v as i64)),
            None => c,
        }
    }

    /// **The point of the change.** The same three candidates, three different rings: under the old
    /// rule one node wins everything; under rendezvous the winners are not all the same node.
    #[test]
    fn rendezvous_spreads_winners_where_lowest_id_concentrates_them() {
        let candidates: Vec<NodeId> = (0..3).map(|i| node(50000 + i)).collect();
        let rings = ["tuple/orders.primary", "blackboard/work.primary", "wiki/council.curator"];

        let old: Vec<String> = rings.iter()
            .map(|r| winner(r, &candidates, Rule::LowestId).unwrap().to_string())
            .collect();
        assert_eq!(old[0], old[1], "lowest-id gives every ring the same winner");
        assert_eq!(old[1], old[2], "which is the coordinator nobody declared");

        let new: Vec<String> = rings.iter()
            .map(|r| winner(r, &candidates, Rule::Rendezvous).unwrap().to_string())
            .collect();
        assert!(
            new.iter().collect::<std::collections::HashSet<_>>().len() > 1,
            "rendezvous must not hand every ring to one node: {new:?}",
        );
    }

    /// Determinism is the property the whole design rests on: same inputs, same answer, on every
    /// node and every run. Order of the candidate list must not matter either — one node's resolve
    /// may return them in a different order than another's.
    #[test]
    fn the_winner_is_deterministic_and_order_independent() {
        let forward: Vec<NodeId> = (0..5).map(|i| node(51000 + i)).collect();
        let mut backward = forward.clone();
        backward.reverse();
        for ring in ["a", "b", "c/d.primary"] {
            let f = winner(ring, &forward, Rule::Rendezvous).unwrap();
            let b = winner(ring, &backward, Rule::Rendezvous).unwrap();
            assert_eq!(f, b, "candidate order must not change the winner ({ring})");
        }
    }

    /// **The rollout safety property.** One old candidate in the set pins *everyone* to the old
    /// rule, so a mixed fleet still agrees. This is what makes the change deployable without a
    /// flag day — and without the stable two-holder state a naive flip would cause.
    #[test]
    fn one_old_candidate_pins_the_whole_ring_to_the_old_rule() {
        let new_only = [cap_with(Some(2)), cap_with(Some(2))];
        assert_eq!(negotiated(new_only.iter()), Rule::Rendezvous);

        let mixed = [cap_with(Some(2)), cap_with(None), cap_with(Some(2))];
        assert_eq!(negotiated(mixed.iter()), Rule::LowestId, "a ring is only as new as its oldest member");

        // An attribute we cannot read is treated as old, never as agreement.
        let malformed = [cap_with(Some(2)), Capability::new("tuple", "x.primary")
            .with(RULE_ATTR, CapValue::Text("two".into()))];
        assert_eq!(negotiated(malformed.iter()), Rule::LowestId, "unreadable is not agreement");

        // A rule from the future is clamped to what this build can actually compute.
        let future = [cap_with(Some(99)), cap_with(Some(2))];
        assert_eq!(negotiated(future.iter()), Rule::Rendezvous, "never claim to compute an unknown ordering");

        assert_eq!(negotiated(std::iter::empty()), Rule::CURRENT, "an empty ring starts on the current rule");
    }

    /// The ring name must actually participate — a separator bug that let `"ab" + "c"` hash like
    /// `"a" + "bc"` would silently collapse distinct rings back onto one winner.
    #[test]
    fn the_ring_name_changes_the_ordering() {
        let candidates: Vec<NodeId> = (0..4).map(|i| node(52000 + i)).collect();
        let mut seen = std::collections::HashSet::new();
        for ring in ["a", "b", "c", "d", "e", "f", "g", "h"] {
            seen.insert(winner(ring, &candidates, Rule::Rendezvous).unwrap().to_string());
        }
        assert!(seen.len() > 1, "eight rings over four nodes must not all pick the same node");
        assert_ne!(weight("ab", &candidates[0]), weight("a", &candidates[0]), "the separator must bite");
    }
    /// `rank` is the ordering `winner` picks the first of, for both rules, over any candidate set.
    #[test]
    fn rank_puts_the_winner_first_and_orders_every_candidate() {
        let ids: Vec<NodeId> = (0..7).map(|i| NodeId::new("127.0.0.1", 9000 + i).unwrap()).collect();
        for rule in [Rule::LowestId, Rule::Rendezvous] {
            for ring in ["demo/echo", "tuple/orders.primary"] {
                let r = rank(ring, &ids, rule);
                assert_eq!(r.len(), ids.len());
                assert_eq!(Some(r[0]), winner(ring, &ids, rule));
                let mut reversed = ids.clone();
                reversed.reverse();
                assert_eq!(rank(ring, &reversed, rule), r, "independent of input order");
            }
        }
    }

    /// Issue #1176: a candidate acts on a view that held still, only once it has heard a peer it was given, and never
    /// before its settle.
    #[test]
    fn a_first_look_waits_for_a_still_view_and_a_peer() {
        let s = std::time::Duration::from_secs;
        let (a, b) = (node(1), node(2));
        let mut alone = FirstLook::default();
        assert!(!alone.ready(s(1), s(2), true, vec![a.clone()]));
        assert!(!alone.ready(s(2), s(3), true, vec![a.clone()]), "still, but the settle grew");
        assert!(alone.ready(s(3), s(3), true, vec![a.clone()]));
        assert!(!FirstLook::default().ready(s(3), s(3), true, vec![a.clone()]), "one look says nothing about moving");

        let mut moving = FirstLook::default();
        moving.ready(s(2), s(3), true, vec![a.clone()]);
        assert!(!moving.ready(s(3), s(3), true, vec![a.clone(), b.clone()]), "a candidate arrived since the last look");
        assert!(moving.ready(s(4), s(3), true, vec![b.clone(), a.clone()]), "the same candidates in another order hold still");

        let mut deaf = FirstLook::default();
        for t in 1..20 {
            assert!(!deaf.ready(s(t), s(10), false, vec![a.clone()]), "still, but it has heard nobody");
        }
        let mut deaf = FirstLook::default();
        assert!(!deaf.ready(s(11), s(10), true, vec![a.clone()]), "what the peer knows may still be arriving");
        assert!(deaf.ready(s(12), s(10), true, vec![a]));
    }

    /// The settle outlasts the backoff now in force, for a node that has peers.
    #[test]
    fn the_settle_covers_the_live_backoff() {
        let s = std::time::Duration::from_secs;
        let agent = |peers: Vec<NodeId>| {
            let mut cfg = crate::GossipConfig::default();
            cfg.reconnect_backoff_secs = 4;
            cfg.bootstrap_peers = peers;
            crate::GossipAgent::new(node(9), cfg)
        };
        let seed = agent(vec![]);
        assert_eq!(settle(&seed, s(1)), s(2));
        seed.task_ctx.peers.pin().insert(node(8), std::time::Instant::now());
        assert_eq!(settle(&seed, s(1)), s(8), "once a peer has found it");
        let a = agent(vec![node(8)]);
        assert_eq!((settle(&a, s(1)), settle(&a, s(10))), (s(8), s(20)));
        a.set_reconnect_backoff_secs(6).unwrap();
        assert_eq!(settle(&a, s(1)), s(12), "raised while it runs");
    }

    /// A candidate is held back while its own advertisement is stamped more than two refreshes ahead, and says so at once
    /// and then each minute, not at each look.
    #[tokio::test]
    async fn a_candidate_is_held_back_by_a_clock_ahead() {
        use mycelium_core::sim_seam::step_wall_clock_for_test as step;
        let s = std::time::Duration::from_secs;
        let agent = crate::GossipAgent::new(node(9), crate::GossipConfig::default());
        let key = "cap/127.0.0.1:9/tuple/x.candidate";
        let mut watch = ClockWatch::default();
        assert_eq!(watch.look(&agent, key, s(10)), None, "no advertisement");
        step(25_000);
        let _ = agent.kv().set(key, bytes::Bytes::from_static(b"ad"));
        step(0);
        let (ahead, say) = watch.look(&agent, key, s(10)).expect("held back");
        assert!(say && ahead > s(24) && ahead <= s(25), "{ahead:?} {say}");
        assert_eq!(watch.look(&agent, key, s(20)), None, "within two refreshes");
        assert!((0..100).all(|_| watch.look(&agent, key, s(10)).is_some_and(|(_, say)| !say)), "said once");
        step(-61_000);
        assert!(watch.look(&agent, key, s(10)).is_some_and(|(_, say)| say), "and again after a minute");
        step(6_000);
        assert_eq!(watch.look(&agent, key, s(10)), None, "the clock has caught up");
        step(0);
    }

    /// Neither wait outlasts twice the settle: a peer that never answers, or a view that never holds still.
    #[test]
    fn a_first_look_ends() {
        let s = std::time::Duration::from_secs;
        let (mut deaf, mut moving) = (FirstLook::default(), FirstLook::default());
        for t in 1..30u16 {
            assert!(!deaf.ready(s(t.into()), s(15), false, vec![node(1)]));
            assert!(!moving.ready(s(t.into()), s(15), true, vec![node(1), node(100 + t)]));
        }
        assert!(deaf.ready(s(30), s(15), false, vec![node(1)]));
        assert!(moving.ready(s(30), s(15), true, vec![node(1), node(200)]));
    }

    #[test]
    fn the_holder_to_keep_is_the_first_by_text() {
        let at = |host: &str| NodeId::new(host, 7100).unwrap();
        assert_eq!(first_by_text([at("10.0.0.9"), at("10.0.0.10")]), Some(at("10.0.0.10")));
        assert_eq!(first_by_text([]), None);
    }

    /// Issue #1176: another holder counts once its advertisement is written again after the first look that saw it, an
    /// episode once however long it lasts, and a holder that replaces another is named though the episode goes on.
    #[test]
    fn a_rival_counts_once_it_is_seen_to_be_alive() {
        let (a, b) = (node(1), node(2));
        let mut w = RivalWatch::default();
        for _ in 0..3 {
            assert!(w.look(vec![(a.clone(), 7)]).is_empty(), "a dead holder's last advertisement");
        }
        assert_eq!(w.stats(), RivalStats::default());
        assert!(w.look(vec![]).is_empty());
        assert!(w.look(vec![(a.clone(), 8)]).is_empty(), "written since, but not since it was seen again");
        assert_eq!(w.look(vec![(a.clone(), 9)]), std::slice::from_ref(&a));
        assert!(w.look(vec![(a.clone(), 9), (b.clone(), 1)]).is_empty(), "it goes on counting between two refreshes");
        assert_eq!(w.stats(), RivalStats { rivals: 1, detected: 1 });
        assert_eq!(w.look(vec![(b.clone(), 2)]), std::slice::from_ref(&b), "the one that took its place is named");
        assert_eq!(w.stats(), RivalStats { rivals: 1, detected: 1 }, "in the same episode");
        w.look(vec![]);
        assert_eq!(w.stats(), RivalStats { rivals: 0, detected: 1 });
        w.look(vec![(b.clone(), 2)]);
        w.look(vec![(b, 3)]);
        assert_eq!(w.stats().detected, 2, "a new episode");
    }
}
