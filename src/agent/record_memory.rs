//! **What this node found in the records it has checked**, by node and by the record's SHA-256, so that a signature is checked
//! once for as long as the record is held.
//!
//! **An entry goes with its record.** Each pass over a node keeps what it looked at and nothing else, so the memory is as large
//! as what the store and the node's kept records hold. There is no cap to fill and nothing is ever cleared: records that any
//! member can write push out nothing that is known of the others. A pass that ends early drops nothing and keeps what it learnt.
//! Records that nobody should have written still cost their first check, and whatever the caller does before it asks here.
//!
//! What may be kept is the caller's to answer for: `V` must be a function of the record's bytes and of what `V` itself names.
//! The clock, the store and "the current roots" are none of those.
//!
//! No lock: a pass writes a node's map once, whole, at its end. Two passes over one node at once each write what they saw, so
//! the first may be lost, which costs a check and never gives a wrong answer.
use std::cell::{Cell, RefCell};
use std::collections::{HashMap, HashSet};
use std::sync::Arc;

use crate::node_id::NodeId;

type Found<V> = HashMap<[u8; 32], V>;

pub(crate) struct RecordMemory<V>(papaya::HashMap<NodeId, Arc<Found<V>>>, papaya::HashMap<NodeId, String>);

impl<V> Default for RecordMemory<V> {
    fn default() -> Self {
        Self(papaya::HashMap::default(), papaya::HashMap::default())
    }
}

impl<V: Copy> RecordMemory<V> {
    /// Begin a pass over `node`'s records.
    pub(crate) fn pass(&self, node: &NodeId) -> Pass<'_, V> {
        let before = self.0.pin().get(node).cloned().unwrap_or_default();
        Pass { memory: self, node: node.clone(), before, now: RefCell::default(), learnt: Cell::new(false), whole: false }
    }

    /// Forget every node not in `nodes`: no pass will visit it again.
    pub(crate) fn only(&self, nodes: &[NodeId]) {
        let nodes: HashSet<&NodeId> = nodes.iter().collect();
        let memory = self.0.pin();
        // Not papaya's `retain` (lock-free-and-atomics, rule 3).
        let gone: Vec<NodeId> = memory.keys().filter(|n| !nodes.contains(n)).cloned().collect();
        for node in gone {
            memory.remove(&node);
        }
        let last = self.1.pin();
        let gone: Vec<NodeId> = last.keys().filter(|n| !nodes.contains(n)).cloned().collect();
        for node in gone {
            last.remove(&node);
        }
    }

    /// How many of `node`'s records it knows.
    #[cfg(test)]
    pub(crate) fn held(&self, node: &NodeId) -> usize {
        self.0.pin().get(node).map_or(0, |found| found.len())
    }
}

/// One pass over a node's records. Dropped, it keeps what it learnt beside what was known; [`finish`](Self::finish)ed, it
/// keeps only what it looked at.
pub(crate) struct Pass<'a, V: Copy> {
    memory: &'a RecordMemory<V>,
    node: NodeId,
    before: Arc<Found<V>>,
    now: RefCell<Found<V>>,
    learnt: Cell<bool>,
    whole: bool,
}

impl<V: Copy> Pass<'_, V> {
    /// The pass looks at the record `digest`: what is known of it.
    pub(crate) fn look(&self, digest: &[u8; 32]) -> Option<V> {
        let mut now = self.now.borrow_mut();
        if let Some(v) = now.get(digest) {
            return Some(*v);
        }
        let known = self.before.get(digest).copied()?;
        now.insert(*digest, known);
        Some(known)
    }

    /// What the pass found in the record `digest`.
    pub(crate) fn learn(&self, digest: [u8; 32], found: V) {
        self.now.borrow_mut().insert(digest, found);
        self.learnt.set(true);
    }

    /// **Where the next checks begin** in `paths`, which are in order: after the last record whose signature was checked, so that each
    /// has its turn.
    pub(crate) fn begins_at<T>(&self, paths: &[T], path: impl Fn(&T) -> &str) -> usize {
        let last = self.memory.1.pin();
        let Some(last) = last.get(&self.node) else { return 0 };
        match paths.partition_point(|p| path(p) <= last.as_str()) {
            at if at == paths.len() => 0,
            at => at,
        }
    }

    /// The signature of the record at `path` was checked, and the next checks begin after it.
    pub(crate) fn checked(&self, path: &str) {
        self.memory.1.pin().insert(self.node.clone(), path.to_string());
    }

    /// The pass has looked at every record of the node.
    pub(crate) fn finish(mut self) {
        self.whole = true;
    }
}

impl<V: Copy> Drop for Pass<'_, V> {
    fn drop(&mut self) {
        let mut now = std::mem::take(self.now.get_mut());
        if !self.whole {
            for (digest, known) in self.before.iter() {
                now.entry(*digest).or_insert(*known);
            }
        }
        if !self.learnt.get() && now.len() == self.before.len() {
            return; // as it was
        }
        if now.is_empty() {
            self.memory.0.pin().remove(&self.node);
        } else {
            self.memory.0.pin().insert(self.node.clone(), Arc::new(now));
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const fn d(i: u8) -> [u8; 32] {
        [i; 32]
    }

    /// A finished pass keeps what it looked at; one that ends early drops nothing and keeps what it learnt; a node nobody
    /// visits again is forgotten.
    #[test]
    fn an_entry_goes_with_its_record() {
        let (memory, a, b) = (RecordMemory::default(), NodeId::new("127.0.0.1", 1).unwrap(), NodeId::new("127.0.0.1", 2).unwrap());
        let first = memory.pass(&a);
        assert_eq!(first.look(&d(1)), None);
        (1..=3).for_each(|i| first.learn(d(i), i));
        assert_eq!(first.look(&d(2)), Some(2), "within the pass too");
        first.finish();
        assert_eq!(memory.held(&a), 3);

        let cut = memory.pass(&a);
        assert_eq!(cut.look(&d(1)), Some(1));
        cut.learn(d(4), 4);
        drop(cut);
        assert_eq!(memory.held(&a), 4, "a pass cut short drops nothing and keeps what it learnt");

        let whole = memory.pass(&a);
        assert_eq!((whole.look(&d(3)), whole.look(&d(4)), whole.look(&d(5))), (Some(3), Some(4), None));
        whole.finish();
        assert_eq!(memory.held(&a), 2, "the records it did not look at are gone");
        assert_eq!(memory.pass(&a).look(&d(1)), None);

        let other = memory.pass(&b);
        other.learn(d(9), 9);
        other.finish();
        memory.only(std::slice::from_ref(&b));
        assert_eq!((memory.held(&a), memory.held(&b)), (0, 1));
        memory.pass(&b).finish();
        assert_eq!(memory.held(&b), 0, "a pass that finds no record leaves nothing");
    }
}
