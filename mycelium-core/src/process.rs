//! **A call in more than one copy names the process it is for.**
//!
//! A call that leaves by relays is in several copies, and a relay may hold one for as long as it likes: in a queue, in a socket, in a
//! machine that is paused. When the callee restarts meanwhile, one copy can have run in the old process and another reach the new
//! one. No rule at a relay can be complete, since only the callee knows which process it is. So each process draws a **name** at its start; a
//! signal to one node carries the name it was sent from and the name it is for; and a process that is not the one named refuses
//! it, before any handler, and answers with its own.
//!
//! - **`to` is 0 on the straight road**: one copy, written at most once, for whoever is there. That is how a call reaches a peer that
//!   has just restarted. Under `[tls]` such a call counts only on the connection of the node that sent it, or a relay could
//!   take the name off.
//! - **The caller chooses the name once for each call, before it signs it**, and passes it down with the call. The core writes that name when the call
//!   leaves by relays and 0 when it goes straight, and looks none up. A caller that knows no name asks ([`PROCESS_ASK`]): a question may
//!   arrive in any number of copies. A call for which no name was found goes the straight road or not at all.
//! - **A refused call is unknown to its caller, never a negative**: the process it was for may have run it.
//!
//! How a name is learned: the answer to a question, and to a refused call; the record `sys/process/{node}`, which a process writes at its start
//! with the time of it, signed under `[tls]`; and, where nothing else is known, any signal of the peer's. All of it is soft state: a wrong name costs a call its answer and never runs it twice.
//!
//! **What it does not cover:** a signal to a group or to all, which has no one process to name.

use crate::node_id::NodeId;
use bytes::Bytes;
use std::sync::atomic::{AtomicU64, Ordering};

/// "Which process are you?" No payload. Answered by [`PROCESS_IS`].
pub const PROCESS_ASK: &str = "sys.process-ask.v1";
/// A process's own name, in the frame's `from`. The payload is the first 8 bytes of the payload of a call it refuses, the correlation nonce of an RPC,
/// or zeros; then when it started (8 bytes).
pub const PROCESS_IS: &str = "sys.process-is.v1";

/// Whether `kind` is one of the two above. They carry nobody's work: a lost question is asked again, by a call that waits and by a shard that holds a
/// signal, so neither is counted among the lost frames to one node.
pub fn about_names(kind: &[u8]) -> bool {
    kind == PROCESS_ASK.as_bytes() || kind == PROCESS_IS.as_bytes()
}

/// How many peers' names are kept. One that is not is read from its record, or asked for.
const KNOWN_MAX: usize = 16_384;

/// How long a question has before another goes to the same peer, and the most that grows to.
pub const ASK_AGAIN_NS: u64 = 250_000_000;
const ASK_AT_MOST_NS: u64 = 2_000_000_000;
/// How many questions are open at a time, one for each peer.
const OPEN_MAX: usize = 256;
/// How long a record that did not verify is not looked at again: its node may have a newer key that is not here yet.
#[cfg(feature = "tls")]
const UNREAD_NS: u64 = 1_000_000_000;

/// A name, and when its process started by its own clock; 0 if it was only heard in passing.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
struct Known { name: u64, started_ms: u64,
    /// The name an answer put aside: its record may still say it, with a later start if a clock was set back.
    gone: u64 }

impl Known {
    /// To a record: the later start counts, and never the name an answer put aside.
    fn gives_way(&self, name: u64, started_ms: u64) -> bool {
        started_ms > self.started_ms && name != self.gone && name != self.name
    }
}

/// This process's name, and the names it knows of its peers' processes.
#[derive(Debug, Default)]
pub struct Names {
    mine:       AtomicU64,
    started_ms: AtomicU64,
    known:      papaya::HashMap<NodeId, Known>,
    /// The peers a question is open to, and since when, in monotonic nanoseconds: one at a time for each.
    /// And how many have gone to it in a row with no answer.
    open:       papaya::HashMap<NodeId, (u64, u32)>,
    /// Raised with every name learned, for whoever waits for one.
    learned:    tokio::sync::watch::Sender<u64>,
    /// The records last found not signed by their node, and when.
    #[cfg(feature = "tls")]
    unread:     papaya::HashMap<NodeId, (Bytes, u64)>,
    /// Records not taken, under `[tls]`, because their node had not signed them.
    pub records_refused: AtomicU64,
    /// Signals refused here: for another process, or, under `[tls]`, brought by a relay with no name.
    pub refused:     AtomicU64,
    /// Calls of this node that a peer refused so.
    pub turned_away: AtomicU64,
    /// Questions sent.
    pub asked:       AtomicU64,
}

impl Names {
    /// Draws this process's name, at each start of the node: 64 bits that are new each time with no journal, also for two starts in one
    /// millisecond, and for two nodes in one operating-system process. The standard library's hasher keys come from the operating
    /// system in every build, the ones without `tls` too, and differ for each hasher. Nobody need be unable to guess it.
    pub fn draw(&self, now_ms: u64) {
        let drawn = crate::sim_seam::input("process/name", "draw", || {
            use std::hash::{BuildHasher, Hasher};
            let mut h = std::collections::hash_map::RandomState::new().build_hasher();
            h.write_u64(now_ms);
            format!("{:016x}", h.finish().max(1))
        });
        self.started_ms.store(now_ms, Ordering::Release);
        self.mine.store(u64::from_str_radix(&drawn, 16).unwrap_or(1), Ordering::Release);
    }

    /// This process's name; 0 before [`draw`](Self::draw).
    pub fn mine(&self) -> u64 {
        self.mine.load(Ordering::Acquire)
    }

    /// The name of `peer`'s process, as far as this node knows.
    pub fn of(&self, peer: &NodeId) -> Option<u64> {
        self.known.pin().get(peer).map(|k| k.name)
    }

    /// The name of `peer`'s process as far as this node knows, and when that process started by its own clock: 0 where only the name was heard.
    pub fn of_since(&self, peer: &NodeId) -> Option<(u64, u64)> {
        self.known.pin().get(peer).map(|k| (k.name, k.started_ms))
    }

    fn set(&self, peer: &NodeId, new: Known, replaces: impl Fn(Known) -> bool) {
        let known = self.known.pin();
        if new.name == 0 || known.get(peer).is_some_and(|old| *old == new || !replaces(*old)) { return; }
        if known.len() >= KNOWN_MAX && !known.contains_key(peer) { known.clear(); }
        known.insert(peer.clone(), new);
        self.learned.send_modify(|n| *n = n.wrapping_add(1));
    }

    /// `peer`'s process answered this node, to a question or to a call that waits: what it says of itself now beats the record of the process
    /// it replaced, whatever start that states.
    pub fn answered(&self, peer: &NodeId, name: u64, started_ms: u64) {
        let gone = self.known.pin().get(peer).map_or(0, |old| if old.name == name { old.gone } else { old.name });
        self.set(peer, Known { name, started_ms, gone }, |_| true);
    }

    /// `peer`'s record says so. Names have no order, so the later start counts; a name only heard in passing gives way.
    pub fn recorded(&self, peer: &NodeId, name: u64, started_ms: u64) {
        self.set(peer, Known { name, started_ms, gone: 0 }, |old| old.gives_way(name, started_ms));
    }

    /// Whether a record that says so would change what is known: only then is it worth verifying.
    pub(crate) fn would_record(&self, peer: &NodeId, name: u64, started_ms: u64) -> bool {
        self.known.pin().get(peer).is_none_or(|old| old.gives_way(name, started_ms))
    }

    /// Whether `value` was found not signed by `peer` a moment ago.
    #[cfg(feature = "tls")]
    pub(crate) fn is_unread(&self, peer: &NodeId, value: &Bytes) -> bool {
        self.unread.pin().get(peer).is_some_and(|(v, at)| v == value && crate::sim_seam::mono_now_ns().saturating_sub(*at) < UNREAD_NS)
    }

    /// `value` is not signed by `peer`: it is read as absent.
    #[cfg(feature = "tls")]
    pub(crate) fn note_unread(&self, peer: &NodeId, value: Bytes) {
        let n = self.records_refused.fetch_add(1, Ordering::Relaxed);
        if n.is_multiple_of(256) { tracing::warn!(%peer, refused = n + 1, "a record of a process's name that its node did not sign: read as absent"); }
        let unread = self.unread.pin();
        if unread.len() >= KNOWN_MAX { unread.clear(); }
        unread.insert(peer.clone(), (value, crate::sim_seam::mono_now_ns()));
    }

    /// A signal of `peer` carried `name`, and nobody had asked: it may be a late one of a process that has gone, so it fills an empty place only.
    pub fn heard(&self, peer: &NodeId, name: u64) {
        self.set(peer, Known { name, started_ms: 0, gone: 0 }, |_| false);
    }

    /// **Test-only:** as if nothing had been heard of `peer`.
    #[cfg(any(test, feature = "test-support"))]
    pub fn forget(&self, peer: &NodeId) {
        self.known.pin().remove(peer);
    }

    /// Whether to ask `peer` now: no question to it is open, or the last one has had its time. That is a quarter of a second for a call that `waits`; for
    /// a signal nobody waits for it doubles with each question that was not answered, to two seconds: a peer that is not there, or was never, would
    /// draw a flood of them.
    pub fn may_ask(&self, peer: &NodeId, waits: bool) -> bool {
        let now = crate::sim_seam::mono_now_ns();
        let may = std::cell::Cell::new(false);
        let open = self.open.pin();
        // The oldest leaves: its peer has had the longest to answer.
        if open.len() >= OPEN_MAX && !open.contains_key(peer)
            && let Some(oldest) = open.iter().min_by_key(|(_, (at, _))| *at).map(|(p, _)| p.clone())
        {
            open.remove(&oldest);
        }
        open.compute(peer.clone(), |cur| {
            let (since, unanswered) = cur.map_or((u64::MAX, 0), |(_, (at, n))| (now.saturating_sub(*at), *n));
            let again = if waits { ASK_AGAIN_NS } else { (ASK_AGAIN_NS << unanswered.saturating_sub(1).min(3)).min(ASK_AT_MOST_NS) };
            if since < again { may.set(false); return papaya::Operation::Abort(()); }
            may.set(true);
            // After a long silence it starts again.
            papaya::Operation::Insert((now, if since > 10 * ASK_AT_MOST_NS { 1 } else { unanswered.saturating_add(1) }))
        });
        may.get()
    }

    /// Changes with every name learned.
    pub fn learned(&self) -> tokio::sync::watch::Receiver<u64> {
        self.learned.subscribe()
    }

    /// Whether a signal to this node that names `to` is for this process. `unnamed_counts`: it came the straight road, or the mesh has no
    /// `[tls]` and nothing could show that it did not.
    pub fn is_for_me(&self, to: u64, unnamed_counts: bool) -> bool {
        if to == 0 { unnamed_counts } else { to == self.mine() }
    }

    /// The value of this process's own record, less its signature.
    pub(crate) fn record(&self) -> String {
        format!("{:016x} {}", self.mine(), self.started_ms.load(Ordering::Acquire))
    }

    /// What a [`PROCESS_IS`] says: the first 8 bytes of what it refuses, if that is why, and when this process started.
    pub fn answer(&self, refused: &[u8]) -> Bytes {
        let mut b = refused.first_chunk::<8>().copied().unwrap_or_default().to_vec();
        b.extend_from_slice(&self.started_ms.load(Ordering::Acquire).to_le_bytes());
        Bytes::from(b)
    }

    /// `peer` answered a question: believed if one is open. An answer nobody asked for is any member's word.
    pub fn answered_question(&self, peer: &NodeId, name: u64, payload: &[u8]) -> bool {
        let Some(started) = answered_start(payload) else { return false };
        let asked = self.open.pin().remove(peer).is_some();
        if asked { self.answered(peer, name, started); }
        asked
    }
}

/// When the process that sent a [`PROCESS_IS`] started.
pub fn answered_start(payload: &[u8]) -> Option<u64> {
    payload.get(8..16).and_then(|b| b.try_into().ok()).map(u64::from_le_bytes)
}

/// The name, the start and the signature a record holds.
pub(crate) fn parse_record(value: &[u8]) -> Option<(u64, u64, Option<&str>)> {
    let mut parts = std::str::from_utf8(value).ok()?.splitn(3, ' ');
    let name = parts.next().filter(|n| n.len() == 16).and_then(|n| u64::from_str_radix(n, 16).ok()).filter(|n| *n != 0)?;
    Some((name, parts.next()?.parse().ok()?, parts.next()))
}

/// **What a node signs of its process's name**, as `identity/process` in its fleet: the node, the name, the start (ms). A string is its `u32` length and
/// its bytes; integers are little-endian.
#[cfg(feature = "tls")]
pub(crate) fn record_payload(node: &str, name: u64, started_ms: u64) -> Vec<u8> {
    let mut b = (node.len() as u32).to_le_bytes().to_vec();
    b.extend_from_slice(node.as_bytes());
    b.extend_from_slice(&name.to_le_bytes());
    b.extend_from_slice(&started_ms.to_le_bytes());
    b
}

#[cfg(test)]
mod tests {
    use super::*;

    fn id(p: u16) -> NodeId { NodeId::new("127.0.0.1", p).unwrap() }

    /// **Two processes have two names, also when they start in the same millisecond**, and a node started again has a new one.
    #[test]
    fn each_start_draws_a_name_of_its_own() {
        let mut drawn = Vec::new();
        for _ in 0..64 { let n = Names::default(); n.draw(1_000); drawn.push(n.mine()); n.draw(1_000); drawn.push(n.mine()); }
        assert!(drawn.iter().all(|n| *n != 0));
        drawn.sort_unstable();
        drawn.dedup();
        assert_eq!(drawn.len(), 128);
    }

    #[test]
    fn a_call_is_run_by_the_process_it_names_and_by_no_other() {
        let me = Names::default();
        me.draw(1);
        for unnamed_counts in [true, false] {
            assert!(me.is_for_me(me.mine(), unnamed_counts));
            assert!(!me.is_for_me(me.mine() ^ 1, unnamed_counts), "TWICE: another process's");
        }
        assert!(me.is_for_me(0, true), "the straight road names nobody");
        assert!(!me.is_for_me(0, false), "TWICE: a relay took the name off");
    }

    /// **What counts when two names are told of one peer**: an answer beats all; of two records the later start; what is heard in passing
    /// only where nothing is known, since a late signal of the last process carries its name still.
    #[test]
    fn an_answer_beats_a_record_and_a_record_beats_what_is_heard() {
        let n = Names::default();
        assert_eq!(n.of(&id(1)), None);
        n.heard(&id(1), 1);
        n.heard(&id(1), 2);
        assert_eq!(n.of(&id(1)), Some(1));
        n.recorded(&id(1), 3, 1_000);
        n.heard(&id(1), 1);
        n.recorded(&id(1), 4, 999);
        assert_eq!(n.of(&id(1)), Some(3), "the older start is the process that has gone");
        n.recorded(&id(1), 5, 2_000);
        assert_eq!(n.of(&id(1)), Some(5));
        n.answered(&id(1), 6, 500);
        assert_eq!(n.of(&id(1)), Some(6), "its clock was set back, and it says itself who it is");
        n.answered(&id(1), 0, 9_000);
        n.recorded(&id(1), 5, 2_000);
        assert_eq!(n.of(&id(1)), Some(6), "the record of the process it replaced is still there");
        n.recorded(&id(1), 7, 2_001);
        assert_eq!(n.of(&id(1)), Some(7));
    }

    #[test]
    fn one_question_is_open_to_a_peer_at_a_time() {
        let n = Names::default();
        assert!(n.may_ask(&id(1), true) && n.may_ask(&id(2), true));
        assert!(!n.may_ask(&id(1), true));
        assert!(!n.answered_question(&id(3), 9, &n.answer(&[])), "nobody asked it");
        assert_eq!(n.of(&id(3)), None);
        assert!(n.answered_question(&id(1), 7, &n.answer(&[])) && !n.answered_question(&id(1), 8, &n.answer(&[])));
        assert_eq!(n.of(&id(1)), Some(7), "a question has one answer");
        assert!(n.may_ask(&id(1), true), "answered, it may be asked again");
        // One that is not answered is asked again after a quarter of a second, and for a signal nobody waits for ever later.
        let asked_ago = |p: u16, ns: u64, n_: u32| { n.open.pin().insert(id(p), (crate::sim_seam::mono_now_ns().saturating_sub(ns), n_)); };
        for (unanswered, again_ms) in [(1, 250), (2, 500), (3, 1_000), (4, 2_000), (9, 2_000)] {
            asked_ago(2, (again_ms - 100) * 1_000_000, unanswered);
            assert!(!n.may_ask(&id(2), false), "{unanswered} unanswered, {} ms ago", again_ms - 100);
            asked_ago(2, again_ms * 1_000_000, unanswered);
            assert!(n.may_ask(&id(2), false), "{unanswered} unanswered, {again_ms} ms ago");
            assert_eq!(n.open.pin().get(&id(2)).unwrap().1, unanswered + 1);
            asked_ago(2, 250_000_000, unanswered);
            assert!(n.may_ask(&id(2), true), "a call that waits does not wait longer for it");
        }
        for p in 0..OPEN_MAX as u16 { assert!(n.may_ask(&id(1_000 + p), true)); }
        assert_eq!(n.open.pin().len(), OPEN_MAX);
        assert!(n.may_ask(&id(1), true), "the oldest has left");
    }

    #[test]
    fn a_record_is_read_back_and_nothing_else_is() {
        let n = Names::default();
        n.draw(1_234);
        assert_eq!(parse_record(n.record().as_bytes()), Some((n.mine(), 1_234, None)));
        assert_eq!(parse_record(b"0000000000000001 5 c2ln"), Some((1, 5, Some("c2ln"))));
        for bad in [&b""[..], b"1", b"0000000000000000 1", b"zzzzzzzzzzzzzzzz 1", b"0000000000000001", b"0000000000000001 x", b"001 1"] { assert_eq!(parse_record(bad), None); }
    }

    /// **What the record signs is what the vectors state**, made without this code.
    #[cfg(feature = "tls")]
    #[test]
    fn a_name_records_payload_is_the_vectors() {
        let file: serde_json::Value = serde_json::from_str(include_str!("../../tests/fixtures/sig-v3/identity__process.json")).unwrap();
        for v in file["vectors"].as_array().unwrap() {
            let (s, n) = (|k: &str| v["states"][k].as_str().unwrap(), |k: &str| v["states"][k].as_u64().unwrap());
            let ours: String = record_payload(s("node"), n("process"), n("started_ms")).iter().map(|b| format!("{b:02x}")).collect();
            assert_eq!(ours, v["payload_hex"].as_str().unwrap());
        }
    }
}
