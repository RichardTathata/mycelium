//! The seams production code reaches the kernel through: clocks, named RNG streams, storage.
//!
//! # Why the two clocks are separate
//!
//! Wall time and monotonic time are different seams, not one with two names. Wall time **jumps** —
//! an operator corrects it, NTP steps it, a container resumes — and a lease that treats a jump as
//! elapsed time expires early. Monotonic time does not jump and cannot be compared across
//! processes. Code that reads one when it meant the other is a real bug class, and a harness that
//! recorded them as one `time` seam could not replay the jump that exposes it.
//!
//! # Why the RNG is named streams rather than one generator
//!
//! Two subsystems drawing from one generator are coupled: adding a draw in gossip shifts every
//! later value in consensus, and a replay of *changed code* diverges everywhere instead of at the
//! change. Named streams keep a draw local to the thing that drew it, so scenario replay attributes
//! a divergence to the code that actually moved.
//!
//! # The canonical request for a write
//!
//! [`fs_request`] is where PR 2's gate lives. A write's request carries the **content hash of the
//! bytes**, the target, the offset, and the flags that change the write's meaning — never the
//! length alone. Two WAL records of equal length are a different write; a trace recording `len=214`
//! would accept changed content as a faithful replay, which is a harness that re-seeds rather than
//! one that detects divergence.

use crate::kernel::{Divergence, Kernel};
use crate::trace::ChoiceKind;

/// Deterministic sources for a recorded run.
///
/// A recording still has to get its values from somewhere. In exploration these come from a seed,
/// so a run is reproducible before it has ever been recorded; PR 3's adapters will let production's
/// real clock and RNG flow through the same seams instead.
#[derive(Clone, Debug)]
pub struct Sources {
    wall_ms:  u64,
    mono_ns:  u64,
    seed:     u64,
    /// How far the wall clock advances per read. Zero is legitimate and worth testing: two reads in
    /// the same millisecond is the common case, and code that assumes time always moves is wrong.
    pub wall_step_ms: u64,
    /// How far the monotonic clock advances per read.
    pub mono_step_ns: u64,
    /// The draws made so far on each node's streams. Here and not on [`Seams`], which production code builds for each
    /// read (`mycelium_core::sim_seam`): a counter there never moved, and every draw was its stream's first (#891).
    draws: std::collections::HashMap<(String, String), u64>,
}

impl Sources {
    /// Where the simulated monotonic clock starts.
    ///
    /// Matches `mycelium_core::sim_seam::MONO_ORIGIN_NS`, and for the same reason: a point *before*
    /// the run began has to be representable, or code that reconstructs "this arrived `age` ago"
    /// clamps to the origin under the kernel but not in production — which would make the harness
    /// disagree with the thing it is modelling, in exactly the direction that hides a bug.
    pub const MONO_ORIGIN_NS: u64 = 365 * 24 * 60 * 60 * 1_000_000_000;

    /// Sources seeded for exploration. `wall_ms` is the run's starting wall time.
    pub fn seeded(seed: u64, wall_ms: u64) -> Self {
        Self {
            wall_ms,
            mono_ns: Self::MONO_ORIGIN_NS,
            seed,
            wall_step_ms: 1,
            mono_step_ns: 1_000_000,
            draws: Default::default(),
        }
    }

    /// Advance and read the wall clock.
    fn wall(&mut self) -> u64 {
        let now = self.wall_ms;
        self.wall_ms = self.wall_ms.saturating_add(self.wall_step_ms);
        now
    }

    /// Advance and read the monotonic clock, in nanoseconds since the run began.
    fn mono(&mut self) -> u64 {
        let now = self.mono_ns;
        self.mono_ns = self.mono_ns.saturating_add(self.mono_step_ns);
        now
    }

    /// Step the wall clock without a read — a clock jump, forward or back.
    ///
    /// Back is the case that matters: a lease holder that treats a backward jump as elapsed time
    /// expires early, and that is only reachable in a test if the harness can do this.
    pub fn jump_wall_ms(&mut self, delta: i64) {
        self.wall_ms = self.wall_ms.saturating_add_signed(delta);
    }

    /// Elapse `ms` of simulated time: **both** clocks move together, as they do when a process
    /// actually waits. Contrast [`jump_wall_ms`](Self::jump_wall_ms), which moves only the wall
    /// clock — a jump is not elapsed time, and the monotonic clock must never see one.
    pub fn advance_ms(&mut self, ms: u64) {
        self.wall_ms = self.wall_ms.saturating_add(ms);
        self.mono_ns = self.mono_ns.saturating_add(ms.saturating_mul(1_000_000));
    }

    /// A draw from `stream`. Streams are independent: adding a draw in one does not move another.
    fn rng(&mut self, stream: &str, counter: u64) -> u64 {
        // splitmix64 over (seed, stream hash, counter) — no dependency, and a stream's values do
        // not depend on how many draws other streams made.
        let mut z = self
            .seed
            .wrapping_add(fnv1a(stream).wrapping_mul(0x9E37_79B9_7F4A_7C15))
            .wrapping_add(counter.wrapping_mul(0xBF58_476D_1CE4_E5B9));
        z = (z ^ (z >> 30)).wrapping_mul(0xBF58_476D_1CE4_E5B9);
        z = (z ^ (z >> 27)).wrapping_mul(0x94D0_49BB_1331_11EB);
        z ^ (z >> 31)
    }
}

fn fnv1a(s: &str) -> u64 {
    let mut h: u64 = 0xcbf2_9ce4_8422_2325;
    for b in s.as_bytes() {
        h ^= *b as u64;
        h = h.wrapping_mul(0x1000_0000_01b3);
    }
    h
}

/// What a storage effect returned to the production code.
///
/// `Short` exists because a partial completion is neither success nor failure, and the durability
/// argument turns on it: bytes were written, fewer than asked, and the caller has to decide what it
/// now believes.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum FsOutcome {
    /// All requested bytes were accepted.
    Ok(usize),
    /// Some bytes were accepted — the short write.
    Short(usize),
    /// The effect failed, with the error the caller saw.
    Err(String),
}

impl FsOutcome {
    /// Fuzz hook (§12.6): the recorded-outcome codec, round-tripped.
    ///
    /// `Trace::parse` takes a choice's result as the **verbatim remainder of the line** and does not
    /// interpret it, so the trace target does not reach this second parse. It matters on
    /// `Trace::parse`'s own terms: its rule is that a line which does not parse is an error rather
    /// than a skip, because a hole replays as a different run. A misparse here is swallowed by an
    /// `unwrap_or` at the call site and the replayed code is told the write **failed** when the
    /// recording said it succeeded — a silent divergence, which is the failure this crate exists to
    /// prevent.
    #[doc(hidden)]
    pub fn fuzz_roundtrip(text: &str) -> bool {
        let Some(decoded) = Self::decode(text) else { return false };
        let again = Self::decode(&decoded.encode());
        assert_eq!(
            Some(&decoded),
            again.as_ref(),
            "a recorded outcome did not survive its own round trip",
        );
        true
    }

    fn encode(&self) -> String {
        match self {
            FsOutcome::Ok(n) => format!("Ok({n})"),
            FsOutcome::Short(n) => format!("Short wrote={n}"),
            FsOutcome::Err(e) => format!("Err({e})"),
        }
    }

    fn decode(s: &str) -> Option<Self> {
        if let Some(rest) = s.strip_prefix("Ok(").and_then(|r| r.strip_suffix(')')) {
            return rest.parse().ok().map(FsOutcome::Ok);
        }
        if let Some(rest) = s.strip_prefix("Short wrote=") {
            return rest.parse().ok().map(FsOutcome::Short);
        }
        if let Some(rest) = s.strip_prefix("Err(").and_then(|r| r.strip_suffix(')')) {
            return Some(FsOutcome::Err(rest.to_string()));
        }
        None
    }
}

/// The canonical request for a write — **content hash, target, offset, flags**, never length alone.
///
/// Public because PR 3's adapters must produce exactly this string; a second spelling of the same
/// request would replay as a divergence against a trace that is in fact identical.
pub fn fs_request(op: &str, bytes: &[u8], offset: u64, sync: bool) -> String {
    format!(
        "{op} d=sha256:{} len={} sync={sync} off={offset}",
        hex16(&sha256(bytes)),
        bytes.len()
    )
}

/// Production's view of the kernel, for one node.
pub struct Seams<'k> {
    kernel:   &'k mut Kernel,
    sources:  &'k mut Sources,
    node:     String,
}

impl<'k> Seams<'k> {
    /// The seams for `node`.
    pub fn new(kernel: &'k mut Kernel, sources: &'k mut Sources, node: &str) -> Self {
        Self { kernel, sources, node: node.to_string() }
    }

    /// Read the wall clock, in epoch milliseconds.
    pub fn wall_now_ms(&mut self) -> Result<u64, Divergence> {
        let sources = &mut *self.sources;
        let out = self.kernel.decide(
            Some(&self.node),
            ChoiceKind::Wall,
            "-",
            "now_ms()",
            || sources.wall().to_string(),
        )?;
        Ok(out.parse().unwrap_or(0))
    }

    /// Read the monotonic clock, in nanoseconds since the run began.
    pub fn mono_now_ns(&mut self) -> Result<u64, Divergence> {
        let sources = &mut *self.sources;
        let out = self.kernel.decide(
            Some(&self.node),
            ChoiceKind::Mono,
            "-",
            "now()",
            || sources.mono().to_string(),
        )?;
        Ok(out.parse().unwrap_or(0))
    }

    /// Draw from a named RNG stream.
    pub fn rng_u64(&mut self, stream: &str) -> Result<u64, Divergence> {
        let counter = self.sources.draws.entry((self.node.clone(), stream.to_string())).or_insert(0);
        let n = *counter;
        *counter += 1;
        let sources = &mut *self.sources;
        let out = self.kernel.decide(
            Some(&self.node),
            ChoiceKind::Rng,
            stream,
            "draw(u64)",
            || format!("0x{:016x}", sources.rng(stream, n)),
        )?;
        Ok(u64::from_str_radix(out.trim_start_matches("0x"), 16).unwrap_or(0))
    }

    /// A storage effect.
    ///
    /// `observed` supplies what really happened in `Record`; in `Replay` it is not called and the
    /// recorded outcome is returned. Storage *adapters* — the fault injection, the page-cache and
    /// directory layers — are PR 3; this is the seam they will speak through.
    pub fn fs<F>(
        &mut self,
        file: &str,
        op: &str,
        bytes: &[u8],
        offset: u64,
        sync: bool,
        observed: F,
    ) -> Result<FsOutcome, Divergence>
    where
        F: FnOnce() -> FsOutcome,
    {
        let request = fs_request(op, bytes, offset, sync);
        let out = self.kernel.decide(
            Some(&self.node),
            ChoiceKind::Fs,
            file,
            &request,
            || observed().encode(),
        )?;
        Ok(FsOutcome::decode(&out).unwrap_or(FsOutcome::Err("unparseable recorded outcome".into())))
    }

    /// A bounded-channel send, and what the kernel decided about it.
    ///
    /// Capacity and fullness are *kernel state*: "the queue was full" drops a frame or skips a WAL
    /// append, so it is a schedulable fault, not an accident of timing to be reproduced by luck.
    pub fn chan(
        &mut self,
        stream: &str,
        request: &str,
        observed: impl FnOnce() -> String,
    ) -> Result<String, Divergence> {
        self.kernel.decide(Some(&self.node), ChoiceKind::Chan, stream, request, observed)
    }

    /// A timer: a wait the production code asked for, and how much simulated time it took.
    ///
    /// The request is the wait asked for; the result is the **effective** elapsed time, which is
    /// then applied to both simulated clocks — in both modes, because under a kernel the clocks are
    /// [`Sources`] even while recording, and a wait that left them still would make the recording
    /// disagree with the real sleep that just happened.
    ///
    /// Replay checks the request and *supplies* the result, so an edited `timer` line —
    /// `sleep(1000ms)` → `0`, or → `5000` — makes the replayed wait return that duration. That is
    /// the **hook** for exploring 0 / exact / beyond, not the exploration itself: in exact replay the
    /// clock reads that follow are supplied from the trace too, so they still say what the recording
    /// said. Re-deriving them after an authored wait is scenario replay, a mode this kernel does not
    /// yet have. A result that does not parse is taken as the requested duration: the exact
    /// schedule, the least surprising reading of a damaged line.
    ///
    /// `op` names the kind of wait — `sleep` or `tick` — and is part of the request, so a recorded
    /// sleep cannot be replayed as a tick of the same length: they are different decisions with the
    /// same duration, and a trace that merged them would replay a periodic loop from a one-off wait.
    /// A third op, `stop` (`stop(0ms)`, effective 0), records that a loop was stopped instead of
    /// taking its next wait (#913). The stopper writes it, at the moment it asks the loop to stop
    /// (`mycelium_core::sim_seam::stop_point`; for the tally heartbeat, shutdown); the loop does not.
    pub fn timer(
        &mut self,
        op: &'static str,
        stream: &str,
        requested_ms: u64,
        observed: impl FnOnce() -> u64,
    ) -> Result<u64, Divergence> {
        let out = self.kernel.decide(
            Some(&self.node),
            ChoiceKind::Timer,
            stream,
            &format!("{op}({requested_ms}ms)"),
            || observed().to_string(),
        )?;
        let effective = out.trim().parse().unwrap_or(requested_ms);
        self.sources.advance_ms(effective);
        Ok(effective)
    }

    /// [`timer`](Self::timer), unless the replay's next recorded choice is a different request: then
    /// `Ok(None)` — *not yet* — and the caller waits its turn (zero-gaps Z5, the scheduler seam's
    /// second arm). Recording always decides.
    pub fn timer_if_next(&mut self, op: &'static str, stream: &str, requested_ms: u64) -> Result<Option<u64>, Divergence> {
        let request = format!("{op}({requested_ms}ms)");
        if self.kernel.next_is(Some(&self.node), ChoiceKind::Timer, stream, &request) == Some(false) {
            return Ok(None);
        }
        self.timer(op, stream, requested_ms, || requested_ms).map(Some)
    }

    /// An external input — a token verification, an LLM reply, an MCP response.
    ///
    /// Inputs and faults are the *causal workload*: scenario replay keeps these and lets the kernel
    /// re-derive scheduling, timers and RNG under changed code.
    pub fn input<F>(&mut self, seam: &str, request: &str, observed: F) -> Result<String, Divergence>
    where
        F: FnOnce() -> String,
    {
        self.kernel.decide(Some(&self.node), ChoiceKind::Input, seam, request, observed)
    }
}

// ── A small SHA-256, so the harness has no dependency it does not need ───────────────────────

fn sha256(bytes: &[u8]) -> [u8; 32] {
    use sha2::{Digest, Sha256};
    Sha256::digest(bytes).into()
}

/// First 16 hex characters of a digest — enough to name a write in a trace a human reads, and the
/// full digest is recoverable from the bundle's inputs.
fn hex16(d: &[u8; 32]) -> String {
    use std::fmt::Write as _;
    d.iter().take(8).fold(String::with_capacity(16), |mut s, b| {
        let _ = write!(s, "{b:02x}");
        s
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    /// The digest stays what it is, whatever version of `sha2` computes it: taken with 0.10.9.
    #[test]
    fn a_writes_name_in_a_trace_is_pinned() {
        assert_eq!(hex16(&sha256(b"hello trace")), "130d7443dc1448e4");
    }

    fn seams<'a>(k: &'a mut Kernel, s: &'a mut Sources) -> Seams<'a> {
        Seams::new(k, s, "n1")
    }

    #[test]
    fn the_two_clocks_are_separate_seams() {
        let mut k = Kernel::recording();
        let mut s = Sources::seeded(7, 1_789_000_000_000);
        let mut n = seams(&mut k, &mut s);
        let wall = n.wall_now_ms().unwrap();
        let mono = n.mono_now_ns().unwrap();
        assert_eq!(wall, 1_789_000_000_000);
        assert_eq!(
            mono,
            Sources::MONO_ORIGIN_NS,
            "monotonic time starts at the run's origin, not at the epoch — and the origin is not \
             zero, so a point BEFORE the run began is representable"
        );
        assert!(mono < 1_789_000_000_000_000_000, "and it is nothing like a wall-clock reading");

        let kinds: Vec<_> = k.trace().entries().iter().map(|e| e.kind).collect();
        assert_eq!(kinds, vec![ChoiceKind::Wall, ChoiceKind::Mono]);
    }

    /// A backward jump is the case that matters: a lease holder treating it as elapsed time expires
    /// early, and that is only reachable if the harness can do this.
    #[test]
    fn the_wall_clock_can_jump_backwards_and_the_monotonic_one_cannot_be_asked_to() {
        let mut k = Kernel::recording();
        let mut s = Sources::seeded(7, 1_000_000);
        s.wall_step_ms = 0;
        let mut n = seams(&mut k, &mut s);
        assert_eq!(n.wall_now_ms().unwrap(), 1_000_000);
        drop(n);

        s.jump_wall_ms(-500);
        let mut n = seams(&mut k, &mut s);
        assert_eq!(n.wall_now_ms().unwrap(), 999_500);
    }

    /// Adding a draw in one stream must not move another, or scenario replay of changed code
    /// diverges everywhere instead of at the change.
    #[test]
    fn named_streams_are_independent() {
        let take = |extra: bool| {
            let mut k = Kernel::recording();
            let mut s = Sources::seeded(42, 0);
            let mut n = seams(&mut k, &mut s);
            if extra {
                n.rng_u64("gossip").unwrap();
            }
            n.rng_u64("consensus").unwrap()
        };
        assert_eq!(take(false), take(true), "a draw in gossip must not move consensus");
    }

    #[test]
    fn a_stream_advances_within_itself() {
        let mut k = Kernel::recording();
        let mut s = Sources::seeded(42, 0);
        let mut n = seams(&mut k, &mut s);
        assert_ne!(n.rng_u64("nonce").unwrap(), n.rng_u64("nonce").unwrap());
    }

    /// **A stream advances from one read to the next, though production builds its `Seams` for each** (#891), and each
    /// node's from its own start. Seen failing first with the counter on `Seams`: every draw was the stream's first.
    #[test]
    fn a_stream_advances_across_the_seams_built_for_each_read() {
        let mut k = Kernel::recording();
        let mut s = Sources::seeded(42, 0);
        let mut draw = |node: &str| Seams::new(&mut k, &mut s, node).rng_u64("jitter").unwrap();
        let (a, b, c) = (draw("n1"), draw("n1"), draw("n1"));
        assert!(a != b && b != c && a != c, "every draw is the stream's first: {a:x} {b:x} {c:x}");
        assert_eq!((draw("n2"), draw("n2")), (a, b), "another node's stream starts at its own beginning");
    }

    /// **The request carries content, not length.** This is the property PR 2's gate turns on.
    #[test]
    fn two_writes_of_equal_length_are_different_requests() {
        let a = fs_request("append", b"AAAA", 0, true);
        let b = fs_request("append", b"BBBB", 0, true);
        assert_ne!(a, b, "equal length, different bytes — a different write");
        assert!(a.contains("len=4") && a.contains("sync=true") && a.contains("off=0"));
    }

    #[test]
    fn a_flipped_sync_flag_or_a_moved_offset_is_a_different_request() {
        let base = fs_request("append", b"x", 0, true);
        assert_ne!(base, fs_request("append", b"x", 0, false), "sync changes the meaning");
        assert_ne!(base, fs_request("append", b"x", 8, true), "so does the offset");
    }

    #[test]
    fn a_short_write_survives_the_trace_as_a_short_write() {
        // Neither success nor failure: the durability argument turns on it.
        let mut k = Kernel::recording();
        let mut s = Sources::seeded(1, 0);
        let mut n = seams(&mut k, &mut s);
        let out = n.fs("wal.bin", "append", b"payload", 8192, true, || FsOutcome::Short(96)).unwrap();
        assert_eq!(out, FsOutcome::Short(96));

        let trace = k.trace().clone();
        let mut r = Kernel::replaying(trace);
        let mut s2 = Sources::seeded(1, 0);
        let mut n = Seams::new(&mut r, &mut s2, "n1");
        let replayed =
            n.fs("wal.bin", "append", b"payload", 8192, true, || unreachable!()).unwrap();
        assert_eq!(replayed, FsOutcome::Short(96), "the partial completion replays as itself");
    }

    #[test]
    fn every_outcome_round_trips() {
        for o in [FsOutcome::Ok(214), FsOutcome::Short(96), FsOutcome::Err("EIO".into())] {
            assert_eq!(FsOutcome::decode(&o.encode()), Some(o));
        }
    }
}
