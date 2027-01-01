//! The way from a caller to the node that serves: for a companion's own calls, on a node with a store of the name and on one without.

use super::driver::{which_serves, who_serves};
use super::role::Doors;
use crate::{GossipAgent, NodeId, RpcError, sim_seam};
use bytes::Bytes;
use parking_lot::Mutex;
use std::collections::HashMap;
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering};
use std::time::Duration;
use tokio::sync::watch;

/// The operation that changes nothing, [`Caller`] asks it first. A companion answers it on every node with a store, whatever its role is.
pub const REACH: &str = "reach";
/// A node that is asked whether it can be reached has this long.
const REACH_MS: u64 = 2_000;
/// For this long after a look the node that it found is asked without another look, which reads every advertisement of the namespace. One that
/// serves no more says so, and one that is gone does not answer: either ends it.
const LOOK_COUNTS_MS: u64 = 250;
/// Between two looks for a node that serves: from, and to.
const BACKOFF_MS: (u64, u64) = (20, 500);

/// Why a request was not done at the node it went to. But for `Error`, nothing was done there, so asking again is safe.
#[derive(Debug)]
pub enum Miss<E> {
    /// That node does not serve, and perhaps knows who does.
    Moved(Option<NodeId>),
    /// Another change of the item is being written, and may be refused yet.
    Busy,
    Error(E),
}

impl<E> From<E> for Miss<E> {
    fn from(e: E) -> Miss<E> {
        Miss::Error(e)
    }
}

/// Where a request goes.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum At {
    Here,
    There(NodeId),
}

/// Nobody served until the caller's time was up.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum GaveUp {
    NoneServes,
    /// Another change of the item was being written all the time.
    Busy,
}

/// One companion's calls by name: requests are `{namespace}.{name}.{op}`.
pub struct Caller {
    agent: Arc<GossipAgent>,
    namespace: String,
    name: String,
    /// The node on another address that answered last, and until when a look that found it counts.
    reached: Mutex<Option<(NodeId, u64)>>,
    /// While none that serves is fresh by the clock: by its key the last stamp of each that says it does, and whether that was seen to change.
    written: Mutex<HashMap<Arc<str>, (NodeId, u64, bool)>>,
    closed: AtomicBool,
}

impl Caller {
    pub fn new(agent: Arc<GossipAgent>, namespace: impl Into<String>, name: impl Into<String>) -> Caller {
        Caller { agent, namespace: namespace.into(), name: name.into(), reached: Mutex::new(None), written: Mutex::default(), closed: AtomicBool::new(false) }
    }

    /// No search waits from here on.
    pub fn close(&self) {
        self.closed.store(true, Ordering::Release);
    }

    /// Ask `to`, which a [`Search`] named. An answer that does not come leaves open whether it was done.
    pub async fn call(&self, to: &NodeId, op: &str, request: Bytes, within: Duration) -> Result<Bytes, RpcError> {
        let message: Arc<str> = format!("{}.{}.{op}", self.namespace, self.name).into();
        // one that is full did not run it, and is asked again within the same time
        let answer = self.agent.service().rpc_call_when_free(to.clone(), message, request, within).await;
        let mut reached = self.reached.lock();
        match &*reached {
            Some((node, _)) if node == to && answer.is_ok() => {}
            _ => *reached = answer.is_ok().then(|| (to.clone(), 0)),
        }
        answer
    }

    /// **A clock is wrong somewhere**, on the node that serves or on this one: none that serves is fresh by the clock. One that was seen to
    /// write its advertisement again lives, whatever time it says. It counts until it does not answer, or says that it does not serve.
    fn renewed(&self) -> Option<NodeId> {
        let was = self.written.lock().clone();
        let mut is = HashMap::new();
        let found = which_serves(&self.agent, &self.namespace, &self.name, |node, key, _, stamp| {
            is.insert(Arc::clone(key), (node.clone(), stamp));
            was.get(key).is_some_and(|(_, last, again)| *again || *last != stamp)
        });
        // what another search saw or was told meanwhile stays
        let mut written = self.written.lock();
        written.retain(|key, _| is.contains_key(key));
        for (key, (node, stamp)) in is {
            let w = written.entry(key).or_insert((node, stamp, false));
            (w.1, w.2) = (stamp, w.2 || w.1 != stamp);
        }
        found
    }

    /// It has to write again before it counts.
    fn not_there(&self, node: &NodeId) {
        self.written.lock().values_mut().filter(|w| w.0 == *node).for_each(|w| w.2 = false);
    }

    /// Whether the way by [`renewed`](Self::renewed) was ever gone with somebody there.
    #[cfg(test)]
    pub(super) fn went_by_renewal(&self) -> bool {
        !self.written.lock().is_empty()
    }

    /// Look for a node that serves, for `wait` at most. `doors` are those of this node's own store.
    pub fn search(&self, doors: Option<watch::Receiver<Doors>>, wait: Duration) -> Search<'_> {
        Search { caller: self, doors, until_ms: super::store::now_ms().saturating_add(wait.as_millis() as u64), backoff_ms: BACKOFF_MS.0, told: None, follows: false }
    }
}

/// One call's search. [`next`](Self::next), ask there, and [`missed`](Self::missed) if it was not done; again until it is.
///
/// **A node that has not answered yet, or that did not the last time, is first asked something that changes nothing** ([`REACH`]). One that
/// died is still advertised for a while, and one that has just begun to serve may have no way back to this node: an item whose
/// hand-out is lost on the way stays away until its lease ends.
pub struct Search<'a> {
    caller: &'a Caller,
    doors: Option<watch::Receiver<Doors>>,
    until_ms: u64,
    backoff_ms: u64,
    /// The last node asked named this one.
    told: Option<NodeId>,
    follows: bool,
}

impl Search<'_> {
    fn server(&self) -> Option<NodeId> {
        let (caller, me) = (self.caller, self.caller.agent.node_id());
        match self.doors.as_ref().map(|d| d.borrow().clone()) {
            Some(Doors::Open) => return Some(me.clone()),
            Some(Doors::Shut { ask_instead: Some(node), .. }) => return Some(node),
            _ => {}
        }
        who_serves(&caller.agent, &caller.namespace, &caller.name).or_else(|| caller.renewed()).filter(|n| n != me)
    }

    /// The node to ask. `None`: none that can be reached is known, which [`missed`](Self::missed) takes as `Moved(None)`.
    pub async fn next(&mut self) -> Option<At> {
        let caller = self.caller;
        self.follows = self.told.is_some();
        // a store of this node's own knows better
        if self.doors.is_none() && !self.follows
            && let Some((node, until_ms)) = &*caller.reached.lock()
            && super::store::now_ms() < *until_ms
        {
            return Some(At::There(node.clone()));
        }
        let node = self.told.take().or_else(|| self.server())?;
        if node == *caller.agent.node_id() {
            return Some(At::Here);
        }
        // a direct route: without it a request to a node that is no active peer is relayed through the fleet
        caller.agent.connect_peer(node.clone());
        if caller.reached.lock().as_ref().is_none_or(|r| r.0 != node) {
            if caller.call(&node, REACH, Bytes::new(), Duration::from_millis(REACH_MS)).await.is_err() {
                caller.not_there(&node);
                return None;
            }
        }
        if !self.follows
            && let Some((reached, until_ms)) = &mut *caller.reached.lock()
            && *reached == node
        {
            *until_ms = super::store::now_ms() + LOOK_COUNTS_MS;
        }
        Some(At::There(node))
    }

    /// It was not done there. `Ok`: look again.
    pub async fn missed(&mut self, moved: Option<Option<NodeId>>) -> Result<(), GaveUp> {
        let denied = self.caller.reached.lock().as_mut().filter(|_| moved.is_some()).map(|(node, until_ms)| {
            *until_ms = 0;
            node.clone()
        });
        denied.iter().for_each(|node| self.caller.not_there(node));
        if let Some(Some(node)) = &moved
            && !self.follows
        {
            self.told = Some(node.clone());
            return Ok(());
        }
        if super::store::now_ms() + self.backoff_ms >= self.until_ms || self.caller.closed.load(Ordering::Acquire) {
            return Err(if moved.is_none() { GaveUp::Busy } else { GaveUp::NoneServes });
        }
        sim_seam::sleep_ms(&format!("item-store/{}/{}/search", self.caller.namespace, self.caller.name), self.backoff_ms).await;
        self.backoff_ms = (self.backoff_ms * 2).min(BACKOFF_MS.1);
        Ok(())
    }
}

/// Do `$op` at the node that serves, `$at`, and again elsewhere while it is not done. `$gave_up` makes the caller's own error.
/// (A macro: a closure that is async and borrows is not known to be `Send`.)
#[doc(hidden)]
#[macro_export]
macro_rules! ask_who_serves {
    ($search:expr, $gave_up:expr, |$at:ident| $op:expr) => {{
        let mut search = $search;
        loop {
            let done: Result<_, $crate::item_ledger::caller::Miss<_>> = match search.next().await {
                Some($at) => async { $op }.await,
                None => Err($crate::item_ledger::caller::Miss::Moved(None)),
            };
            let moved = match done {
                Ok(done) => break Ok(done),
                Err($crate::item_ledger::caller::Miss::Error(e)) => break Err(e),
                Err($crate::item_ledger::caller::Miss::Moved(node)) => Some(node),
                Err($crate::item_ledger::caller::Miss::Busy) => None,
            };
            if let Err(over) = search.missed(moved).await {
                break Err($gave_up(over));
            }
        }
    }};
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::GossipConfig;

    /// What a look found is asked without another one for a moment; "not me" and an answer that does not come each end that at once.
    #[tokio::test]
    async fn what_a_look_found_counts_until_it_is_denied() {
        let id = |port| NodeId::new("127.0.0.1", port).unwrap();
        let [me, other] = [id(crate::test_util::alloc_port()), id(crate::test_util::alloc_port())];
        let mut config = GossipConfig::default();
        config.bind_address = "127.0.0.1".into();
        config.bind_port = me.to_socket_addr().port();
        let agent = Arc::new(GossipAgent::new(me, config));
        agent.start().await.unwrap();
        // nobody is advertised, so a look finds nobody
        let caller = Caller::new(Arc::clone(&agent), "shop", "orders");
        let wait = Duration::from_secs(5);
        let found = || *caller.reached.lock() = Some((other.clone(), u64::MAX));
        assert_eq!(caller.search(None, wait).next().await, None);
        found();
        let mut search = caller.search(None, wait);
        assert_eq!(search.next().await, Some(At::There(other.clone())));
        search.missed(Some(None)).await.unwrap();
        assert_eq!(search.next().await, None, "it said that it does not serve");
        found();
        assert!(caller.call(&other, "put", Bytes::new(), Duration::from_millis(50)).await.is_err());
        assert_eq!(caller.search(None, wait).next().await, None, "it did not answer");
        *caller.reached.lock() = Some((other.clone(), 0));
        assert_eq!(caller.search(None, wait).next().await, None, "the look is too long ago");
        agent.shutdown().await;
    }
}
