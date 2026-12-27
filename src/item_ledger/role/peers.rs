//! A few nodes and something about each, always in one order: a step of the machine must not depend on a hash's.

use crate::NodeId;

#[derive(Clone, Debug)]
pub(super) struct Peers<V>(Vec<(NodeId, V)>);

impl<V> Default for Peers<V> {
    fn default() -> Self {
        Peers(Vec::new())
    }
}

impl<V> Peers<V> {
    pub fn get(&self, node: &NodeId) -> Option<&V> {
        self.0.iter().find(|(n, _)| n == node).map(|(_, v)| v)
    }

    pub fn get_mut(&mut self, node: &NodeId) -> Option<&mut V> {
        self.0.iter_mut().find(|(n, _)| n == node).map(|(_, v)| v)
    }

    pub fn has(&self, node: &NodeId) -> bool {
        self.get(node).is_some()
    }

    pub fn set(&mut self, node: &NodeId, value: V) {
        match self.get_mut(node) {
            Some(old) => *old = value,
            None => {
                self.0.push((node.clone(), value));
                self.0.sort_by_key(|(n, _)| n.to_string());
            }
        }
    }

    pub fn remove(&mut self, node: &NodeId) {
        self.0.retain(|(n, _)| n != node);
    }

    pub fn retain(&mut self, mut keep: impl FnMut(&NodeId, &mut V) -> bool) {
        self.0.retain_mut(|(n, v)| keep(n, v));
    }

    pub fn iter(&self) -> impl Iterator<Item = (&NodeId, &V)> {
        self.0.iter().map(|(n, v)| (n, v))
    }

    pub fn iter_mut(&mut self) -> impl Iterator<Item = (&NodeId, &mut V)> {
        self.0.iter_mut().map(|(n, v)| (&*n, v))
    }

    pub fn clear(&mut self) {
        self.0.clear();
    }
}
