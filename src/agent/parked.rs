//! **This node's own `Individual` frames that no peer could be handed to**, held by a gossip shard until the forwarding
//! set changes (#817, #990).
//!
//! A node can owe a reply to a caller it has not yet heard from: a seed with no bootstrap peers is called before the
//! caller's `Ping` or SWIM's word of it arrives, and a node that has just restarted knows nobody. The frame then has no
//! route and no other copy, and used to be dropped at once. It waits here instead, and is routed again, by the same
//! rules, when the forwarding set changes.
//!
//! **Only a frame this node originated, and handed to no one, is held**: no copy of it exists anywhere else, so routing
//! it later is its first sending and cannot run a request twice. A relayed frame is not held, since another relay may
//! have delivered it. Nor does the node dial the address the frame names: a request's sender is not authenticated, and
//! a reply must not make this node connect to an address of a forger's choosing. The bounds are [`PARKED_MAX`],
//! [`PARKED_MAX_BYTES`] and [`PARKED_MS`], per shard; a frame past one is counted `no_route`.

use crate::framing::ForwardHint;
use bytes::Bytes;
use std::collections::VecDeque;

/// Most frames one shard holds.
pub(super) const PARKED_MAX: usize = 64;
/// Most bytes one shard holds; a single larger frame is not held.
pub(super) const PARKED_MAX_BYTES: usize = 1024 * 1024;
/// How long a frame is held. One default health interval: membership has long since named a live caller by then.
pub(super) const PARKED_MS: u64 = 10_000;

/// A frame on its way through a shard, and when it was first parked, if it was.
pub(super) struct ParkedFrame {
    pub(super) data:        Bytes,
    pub(super) sender_hash: u64,
    pub(super) hint:        ForwardHint,
    /// Monotonic nanoseconds; kept when the frame is parked again, so it is held for [`PARKED_MS`] in all.
    pub(super) since:       Option<u64>,
}

/// The frames one shard holds, oldest first.
#[derive(Default)]
pub(super) struct Parked {
    frames: VecDeque<ParkedFrame>,
    bytes:  usize,
}

impl Parked {
    /// Holds `f`, or says there is no room for it.
    pub(super) fn park(&mut self, mut f: ParkedFrame) -> bool {
        if self.frames.len() >= PARKED_MAX || self.bytes.saturating_add(f.data.len()) > PARKED_MAX_BYTES {
            return false;
        }
        f.since.get_or_insert_with(mycelium_core::sim_seam::mono_now_ns);
        self.bytes += f.data.len();
        self.frames.push_back(f);
        true
    }

    /// Time left to the oldest frame, or `None` with none held.
    pub(super) fn oldest_left_ms(&self) -> Option<u64> {
        self.frames.front().map(left_ms)
    }

    /// Takes the frames whose time has ended.
    pub(super) fn take_expired(&mut self) -> Vec<ParkedFrame> {
        let mut out = Vec::new();
        while self.frames.front().is_some_and(|f| left_ms(f) == 0) {
            let Some(f) = self.frames.pop_front() else { break };
            self.bytes -= f.data.len();
            out.push(f);
        }
        out
    }

    /// Takes every frame.
    pub(super) fn take_all(&mut self) -> VecDeque<ParkedFrame> {
        self.bytes = 0;
        std::mem::take(&mut self.frames)
    }
}

fn left_ms(f: &ParkedFrame) -> u64 {
    let held = mycelium_core::sim_seam::mono_since(f.since.unwrap_or(0)).as_millis();
    PARKED_MS.saturating_sub(u64::try_from(held).unwrap_or(u64::MAX))
}

#[cfg(test)]
mod tests {
    use super::*;

    fn frame(len: usize, since: Option<u64>) -> ParkedFrame {
        ParkedFrame { data: Bytes::from(vec![0; len]), sender_hash: 1, hint: ForwardHint::All, since }
    }

    #[test]
    fn what_is_held_is_bounded_in_frames_and_in_bytes() {
        let mut p = Parked::default();
        for _ in 0..PARKED_MAX {
            assert!(p.park(frame(1, None)));
        }
        assert!(!p.park(frame(1, None)), "a frame past the count is refused");
        assert_eq!(p.take_all().len(), PARKED_MAX);

        assert!(!p.park(frame(PARKED_MAX_BYTES + 1, None)), "a frame larger than the whole room is refused");
        assert!(p.park(frame(PARKED_MAX_BYTES, None)));
        assert!(!p.park(frame(1, None)), "a frame past the bytes is refused");
        p.take_all();
        assert!(p.park(frame(1, None)), "taking the frames gives their room back");
    }

    #[test]
    fn a_frame_parked_again_keeps_its_first_time() {
        let mut p = Parked::default();
        assert!(p.oldest_left_ms().is_none());
        assert!(p.park(frame(1, None)));
        assert!(p.take_expired().is_empty(), "a fresh frame has time left");
        let mut f = p.take_all().pop_front().unwrap();
        let first = f.since;
        assert!(first.is_some());
        f.since = first;
        assert!(p.park(f));
        assert_eq!(p.take_all().pop_front().unwrap().since, first);
    }
}
