//! **This node's own `Individual` frames that no peer could be handed to**, held by a gossip shard until the forwarding
//! set changes (#817, #990).
//!
//! A node can owe a reply to a caller it has not yet heard from: a seed with no bootstrap peers is called before the
//! caller's `Ping` or SWIM's word of it arrives, and a node that has just restarted knows nobody. The frame then has no
//! route and no other copy, and used to be dropped at once. It waits here instead, and is routed again, by the same
//! rules, when the forwarding set changes. So does a signal for which only relays are left while the name of the peer's process is not known
//! (`mycelium_core::process`): it is routed again when a name is learned, and until then the
//! shard looks for the name: the one question of its emitter, or the answer, may be lost.
//!
//! **A request is held only while its caller waits** ([`ForwardHint::Own`]): sent later, it would run for nobody.
//!
//! **Only a frame this node originated, and handed to no one, is held.** Routed later, it is sent for the first time. A
//! relayed frame is not held, since another relay may have delivered it, to a process that has since restarted. Nor does the node dial the address the frame names: a request's sender is not authenticated, and
//! a reply must not make this node connect to an address of a forger's choosing. The bounds are [`PARKED_MAX`],
//! [`PARKED_MAX_BYTES`] and [`PARKED_MS`], per shard; a frame past one, or past its caller, is counted `no_route`.

use crate::framing::ForwardHint;
use mycelium_core::framing::CallName;
use bytes::Bytes;
use std::collections::VecDeque;

/// Most frames one shard holds.
pub(super) const PARKED_MAX: usize = 64;
/// Most bytes one shard holds; a single larger frame is not held.
pub(super) const PARKED_MAX_BYTES: usize = 1024 * 1024;
/// Of those, the most that wait for a name, in frames and in bytes, and the most of them for one target.
pub(super) const NAMELESS_MAX: usize = 48;
pub(super) const NAMELESS_MAX_BYTES: usize = PARKED_MAX_BYTES / 4 * 3;
pub(super) const NAMELESS_PER_TARGET: usize = 16;
/// How long a frame is held. One default health interval: membership has long since named a live caller by then.
pub(crate) const PARKED_MS: u64 = 10_000;

/// A frame on its way through a shard, and when it was first parked, if it was.
pub(super) struct ParkedFrame {
    pub(super) data:        Bytes,
    pub(super) sender_hash: u64,
    pub(super) hint:        ForwardHint,
    /// For a signal of this node's own with no process named yet: which one it names if it leaves by relays.
    pub(super) name:        Option<CallName>,
    /// It was parked for want of its target's name; so set by [`Parked::park`].
    pub(super) nameless:    bool,
    /// Monotonic nanoseconds; kept when the frame is parked again, so it is held for [`PARKED_MS`] in all.
    pub(super) since:       Option<u64>,
    /// The instant a request's caller stops waiting.
    pub(super) until:       Option<u64>,
    /// It is a reply ([`ForwardHint::Reply`]).
    pub(super) reply:       bool,
    /// What relays are given in its place, if it is not signed.
    pub(super) sealed:      Option<mycelium_core::framing::Sealed>,
}

impl ParkedFrame {
    pub(super) fn target(&self) -> Option<&crate::node_id::NodeId> {
        match &self.hint {
            ForwardHint::Individual(target) => Some(target),
            _ => None,
        }
    }

    /// Time left before it may no longer be sent. A frame never parked, with no caller, has all of it.
    pub(super) fn left_ms(&self) -> u64 {
        let ends = self.since.map(|s| s.saturating_add(PARKED_MS * 1_000_000)).into_iter().chain(self.until).min();
        let now = mycelium_core::sim_seam::mono_now_ns();
        // Rounded up: a wait for the time left must not end before it.
        ends.map_or(PARKED_MS, |e| e.saturating_sub(now).div_ceil(1_000_000))
    }
}

/// The frames one shard holds, oldest first.
#[derive(Default)]
pub(super) struct Parked {
    frames: VecDeque<ParkedFrame>,
    bytes:  usize,
}

impl Parked {
    /// Holds `f` and returns the frames that found no place: `f` itself, or older ones that wait for a name and give way to it. `nameless`: `f` waits for
    /// the name of its target's process. Such frames take no more than their share of the room, and no target more than its own, since anything can name a
    /// node that is not there. The oldest gives way: a node that is there answers within milliseconds.
    pub(super) fn park(&mut self, mut f: ParkedFrame, nameless: bool) -> Vec<ParkedFrame> {
        f.nameless = nameless;
        let mut out = Vec::new();
        let (most, most_bytes) = if nameless { (NAMELESS_MAX, NAMELESS_MAX_BYTES) } else { (PARKED_MAX, PARKED_MAX_BYTES) };
        if f.data.len() > most_bytes || (nameless && self.frames.iter().filter(|p| p.nameless && p.target() == f.target()).count() >= NAMELESS_PER_TARGET) {
            return vec![f];
        }
        loop {
            let (held, bytes) = self.frames.iter().filter(|p| p.nameless).fold((0, 0), |(n, b), p| (n + 1, b + p.data.len()));
            let full = self.frames.len() >= PARKED_MAX || self.bytes.saturating_add(f.data.len()) > PARKED_MAX_BYTES;
            let over = nameless && (held >= most || bytes + f.data.len() > most_bytes);
            if !full && !over { break; }
            // Another target's first; its own, if there is none, would only change places.
            let Some(at) = self.frames.iter().position(|p| p.nameless && p.target() != f.target()) else {
                out.push(f);
                return out;
            };
            if let Some(gone) = self.frames.remove(at) {
                self.bytes -= gone.data.len();
                out.push(gone);
            }
        }
        f.since.get_or_insert_with(mycelium_core::sim_seam::mono_now_ns);
        self.bytes += f.data.len();
        self.frames.push_back(f);
        out
    }

    /// The nodes whose process's name a frame here waits for, each once.
    pub(super) fn nameless(&self) -> Vec<crate::node_id::NodeId> {
        let mut out: Vec<crate::node_id::NodeId> = Vec::new();
        for f in &self.frames {
            if f.nameless
                && let Some(target) = f.target()
                && !out.contains(target)
            {
                out.push(target.clone());
            }
        }
        out
    }

    /// Time left to the frame whose time ends first, or `None` with none held.
    pub(super) fn first_left_ms(&self) -> Option<u64> {
        self.frames.iter().map(ParkedFrame::left_ms).min()
    }

    /// Takes the frames whose time has ended.
    pub(super) fn take_expired(&mut self) -> Vec<ParkedFrame> {
        let (ended, kept): (Vec<_>, Vec<_>) = self.take_all().into_iter().partition(|f| f.left_ms() == 0);
        self.bytes = kept.iter().map(|f| f.data.len()).sum();
        self.frames = kept.into();
        ended
    }

    /// Takes every frame.
    pub(super) fn take_all(&mut self) -> VecDeque<ParkedFrame> {
        self.bytes = 0;
        std::mem::take(&mut self.frames)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn frame(len: usize, since: Option<u64>) -> ParkedFrame {
        ParkedFrame { data: Bytes::from(vec![0; len]), sender_hash: 1, hint: ForwardHint::All, name: None, nameless: false, since, until: None, reply: false, sealed: None }
    }

    #[test]
    fn what_is_held_is_bounded_in_frames_and_in_bytes() {
        let mut p = Parked::default();
        for _ in 0..PARKED_MAX {
            assert!(p.park(frame(1, None), false).is_empty());
        }
        assert!(!p.park(frame(1, None), false).is_empty(), "a frame past the count is refused");
        assert_eq!(p.take_all().len(), PARKED_MAX);

        assert!(!p.park(frame(PARKED_MAX_BYTES + 1, None), false).is_empty(), "a frame larger than the whole room is refused");
        assert!(p.park(frame(PARKED_MAX_BYTES, None), false).is_empty());
        assert!(!p.park(frame(1, None), false).is_empty(), "a frame past the bytes is refused");
        p.take_all();
        assert!(p.park(frame(1, None), false).is_empty(), "taking the frames gives their room back");
    }

    #[test]
    fn a_frame_parked_again_keeps_its_first_time() {
        let mut p = Parked::default();
        assert!(p.first_left_ms().is_none());
        assert!(p.park(frame(1, None), false).is_empty());
        assert!(p.take_expired().is_empty(), "a fresh frame has time left");
        let mut f = p.take_all().pop_front().unwrap();
        let first = f.since;
        assert!(first.is_some());
        f.since = first;
        assert!(p.park(f, false).is_empty());
        assert_eq!(p.take_all().pop_front().unwrap().since, first);
    }

    #[test]
    fn a_request_is_held_no_longer_than_its_caller_waits() {
        let now = mycelium_core::sim_seam::mono_now_ns;
        let mut p = Parked::default();
        assert!(p.park(frame(1, None), false).is_empty());
        assert!(p.park(ParkedFrame { until: Some(now() + 3_600_000_000_000), ..frame(2, None) }, false).is_empty(), "a caller that waits an hour");
        assert!(p.first_left_ms().is_some_and(|ms| (PARKED_MS - 5_000..=PARKED_MS).contains(&ms)), "is held no longer than a reply");
        assert!(p.park(ParkedFrame { until: Some(now()), ..frame(3, None) }, false).is_empty());
        assert_eq!(p.first_left_ms(), Some(0));
        let ended = p.take_expired();
        assert_eq!(ended.iter().map(|f| f.data.len()).collect::<Vec<_>>(), [3], "wherever it stands in the queue");
        assert_eq!((p.bytes, p.take_all().len()), (3, 2));
    }

    /// **Signals for a name that does not come take no room from the rest**: one unknown target has sixteen places, all of them forty-eight of sixty-four, and
    /// the oldest gives way to a newcomer.
    #[test]
    fn signals_for_unknown_nodes_leave_room_for_the_rest() {
        let to = |port: u16| ParkedFrame { hint: ForwardHint::Individual(crate::node_id::NodeId::new("127.0.0.1", port).unwrap()), ..frame(1, None) };
        let port = |f: &ParkedFrame| f.target().unwrap().to_socket_addr().port();
        let mut p = Parked::default();
        for _ in 0..NAMELESS_PER_TARGET { assert!(p.park(to(1), true).is_empty()); }
        assert_eq!(p.park(to(1), true).iter().map(port).collect::<Vec<_>>(), [1], "one target has its own share only");
        for n in 0..200u16 { p.park(to(100 + n), true); }
        assert_eq!(p.frames.len(), NAMELESS_MAX);
        assert_eq!(p.park(to(7), true).iter().map(port).collect::<Vec<_>>(), [252], "the oldest gives way to a newcomer");
        for _ in NAMELESS_MAX..PARKED_MAX { assert!(p.park(to(8), false).is_empty(), "and the rest have theirs"); }
        assert_eq!(p.park(to(8), false).iter().map(port).collect::<Vec<_>>(), [253], "a frame without a route goes before one without a name");
        assert_eq!(p.frames.len(), PARKED_MAX);
        assert_eq!(p.bytes, PARKED_MAX);
        assert!(!p.park(ParkedFrame { data: Bytes::from(vec![0; NAMELESS_MAX_BYTES + 1]), ..to(9) }, true).is_empty());
    }
}
