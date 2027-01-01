//! **What arrives for a key, for whoever asked to see it.** A watch on the store ([`subscribe_prefix`](crate::kv_handle::KvHandle::subscribe_prefix))
//! says that something changed, and its reader finds what stands there by then. A member that writes over a record without a pause leaves
//! nothing of it to find. An observer registered here is handed the value itself as it reaches this node's store, whether it wins there,
//! loses to a newer one, or finds no room.
//!
//! It is an observation and decides nothing: what is applied is the same with and without it, and an arrival is what somebody wrote, for the
//! observer to verify. Nothing on the apply path waits: a queue that is full drops the arrival and counts it ([`missed`](crate::arrivals::Arrivals::missed)), and the
//! observer goes by the store for those.

use crate::framing::GossipUpdate;
use crate::sim_seam::{chan_try_send, ChanVerdict};
use crate::store::KvState;
use bytes::Bytes;
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::Arc;
use tokio::sync::mpsc;

/// One write that reached this node's store, its own included.
#[derive(Clone, Debug)]
pub struct Arrival {
    /// The key.
    pub key: Arc<str>,
    /// What was written; `None` for a deletion.
    pub value: Option<Bytes>,
}

/// Whether a write is wanted, by its key and its value (`None`: a deletion).
pub type Wants = Arc<dyn Fn(&str, Option<&[u8]>) -> bool + Send + Sync>;

/// What an observer wants to see.
pub struct Wanted {
    /// The recorded channel's name ([`crate::sim_seam`]).
    pub stream: &'static str,
    /// The keys begin with this.
    pub prefix: Arc<str>,
    /// Which of those writes, by the key and the value (`None`: a deletion). Called as a write is applied: it must not wait, and is to cost
    /// little. What it refuses takes no place in the queue, so the closer it looks, the more a member has to send to fill that.
    pub wants: Wants,
    /// No longer value is handed over, since a member chooses the size. It is not counted as missed: what the observer looks for is shorter.
    pub largest: usize,
    /// How many arrivals wait at once.
    pub queue: usize,
}

/// A registration in [`KvStore::arrival_observers`](crate::store::KvStore::arrival_observers).
pub struct Observer {
    wanted: Wanted,
    tx: mpsc::Sender<Arrival>,
    missed: Arc<AtomicU64>,
}

/// The arrivals of one observer. Dropped, it is registered no more from the next such write on.
pub struct Arrivals {
    rx: mpsc::Receiver<Arrival>,
    missed: Arc<AtomicU64>,
}

impl Arrivals {
    /// The next arrival; `None` when the store is gone.
    pub async fn next(&mut self) -> Option<Arrival> {
        self.rx.recv().await
    }

    /// The next one, if it is there already.
    pub fn try_next(&mut self) -> Option<Arrival> {
        self.rx.try_recv().ok()
    }

    /// How many found the queue full since this observer was registered.
    pub fn missed(&self) -> u64 {
        self.missed.load(Ordering::Relaxed)
    }
}

/// Register an observer on `kv`.
pub fn observe(kv: &KvState, wanted: Wanted) -> Arrivals {
    let (tx, rx) = mpsc::channel(wanted.queue);
    let missed = Arc::new(AtomicU64::new(0));
    let id = kv.next_pred_watcher_id.fetch_add(1, Ordering::Relaxed);
    kv.arrival_observers.pin().insert(id, Observer { wanted, tx, missed: Arc::clone(&missed) });
    Arrivals { rx, missed }
}

/// Hand `update` to whoever asked for its key. Called once for each write at the store, before it is applied.
pub(crate) fn hand_over(kv: &KvState, update: &GossipUpdate) {
    let observers = kv.arrival_observers.pin();
    for (id, o) in observers.iter() {
        let value = (!update.is_tombstone).then_some(update.value.as_ref());
        if !update.key.starts_with(o.wanted.prefix.as_ref()) || update.value.len() > o.wanted.largest || !(o.wanted.wants)(&update.key, value) {
            continue;
        }
        // A copy: the value is a slice of the frame it came in, which would stay in memory with it.
        let value = value.map(Bytes::copy_from_slice);
        match chan_try_send(o.wanted.stream, &o.tx, Arrival { key: Arc::clone(&update.key), value }) {
            ChanVerdict::Sent => {}
            ChanVerdict::Full => {
                o.missed.fetch_add(1, Ordering::Relaxed);
                kv.arrivals_missed.fetch_add(1, Ordering::Relaxed);
            }
            // Ids are not used twice.
            ChanVerdict::Closed => {
                observers.remove(id);
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::framing::make_gossip_update_stamped;
    use crate::store::apply_and_notify_reporting;

    fn write(kv: &KvState, key: &str, value: Option<&'static [u8]>, stamp: u64) -> crate::receipt::LocalApplication {
        let me = crate::node_id::NodeId::new("127.0.0.1", 1).unwrap();
        apply_and_notify_reporting(kv, &make_gossip_update_stamped(&me, 1, Arc::from(key), Bytes::from_static(value.unwrap_or_default()), value.is_none(), stamp))
    }

    fn wanted(queue: usize) -> Wanted {
        Wanted { stream: "test/arrivals", prefix: Arc::from("a/"), wants: Arc::new(|k, v| k.ends_with("/x") && v != Some(b"junk")), largest: 4, queue }
    }

    /// **Each write at a key that was asked for is handed over, whatever becomes of it at the store**: one that wins, one that loses, a
    /// deletion, and one the store has no room for; none at another key, none it does not want, and none that is too long. What is applied is the same as without.
    #[test]
    fn what_arrives_is_handed_over_whatever_becomes_of_it() {
        use crate::receipt::LocalApplication::*;
        let (kv, alone) = (KvState::new(1), KvState::new(1));
        let mut arrivals = observe(&kv, wanted(16));
        let writes: [(&str, Option<&'static [u8]>, u64); 8] =
            [("a/1/x", Some(b"new"), 9), ("a/1/x", Some(b"old"), 5), ("a/1/y", Some(b"no"), 9), ("a/1/x", Some(b"junk"), 1), ("a/2/x", Some(b"full"), 9), ("a/1/x", Some(b"long!"), 3), ("a/1/x", None, 10), ("a/3/x", None, 1)];
        let became: Vec<_> = writes.iter().map(|(k, v, s)| write(&kv, k, *v, *s)).collect();
        assert_eq!(became, writes.iter().map(|(k, v, s)| write(&alone, k, *v, *s)).collect::<Vec<_>>());
        assert_eq!(became, [Applied, Superseded, Refused, Superseded, Refused, Superseded, Applied, Applied]);
        let mut seen = Vec::new();
        while let Some(a) = arrivals.try_next() {
            seen.push((a.key.to_string(), a.value.map(|v| v.to_vec())));
        }
        let v = |s: &str| Some(s.as_bytes().to_vec());
        assert_eq!(seen, [("a/1/x".into(), v("new")), ("a/1/x".into(), v("old")), ("a/2/x".into(), v("full")), ("a/1/x".into(), None), ("a/3/x".into(), None)]);
        assert_eq!(arrivals.missed(), 0);
    }

    /// **An observer that does not read holds nobody up**: what finds its queue full is counted, and the store has it. One that is gone is
    /// registered no more.
    #[test]
    fn a_full_queue_is_counted_and_waits_for_nobody() {
        let kv = KvState::new(0);
        let arrivals = observe(&kv, wanted(2));
        for stamp in 1..=5 {
            let _ = write(&kv, "a/1/x", Some(b"v"), stamp);
        }
        assert_eq!((arrivals.missed(), kv.arrivals_missed.load(Ordering::Relaxed), kv.store.pin().get("a/1/x").map(|e| e.timestamp)), (3, 3, Some(5)));
        drop(arrivals);
        let _ = write(&kv, "a/1/x", Some(b"v"), 6);
        assert_eq!(kv.arrival_observers.len(), 0);
    }
}
