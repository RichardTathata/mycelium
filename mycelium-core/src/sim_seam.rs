//! The replay seams, as production reaches them — item 6 PR 3.
//!
//! # The shape, and why it is this shape
//!
//! Every nondeterministic read the coverage map assigns to the kernel gets a function here.
//! Production calls **this** rather than `SystemTime::now` directly, and the `sim` feature decides
//! what that means:
//!
//! - **without `sim`** (every shipped build): the body is the call it replaced, and nothing else.
//!   No indirection, no branch, no kernel — the compiler sees the same code it saw before.
//! - **with `sim`**: the read is routed through a thread-local `mycelium_sim::Kernel`, so it is recorded and,
//!   on replay, checked and supplied.
//!
//! The asymmetry is deliberate. A harness that made production pay for its existence would be
//! refused on those grounds alone, and rightly: this is a testing mechanism, and the substrate owes
//! it nothing at runtime.
//!
//! # Why a thread-local and not a parameter
//!
//! Threading a kernel handle through `Hlc::tick` would put it in the signature of every caller of
//! every clock read — hundreds of sites, most of which have no idea time is involved. The kernel is
//! per-run and single-threaded by construction, so a thread-local is the honest representation of
//! what it already is. It also means a call that *forgets* the seam is invisible rather than a
//! compile error, which is exactly why `scripts/check-sim-seams.sh` exists.
//!
//! # What a divergence does here
//!
//! It panics, with both sides printed. A clock read cannot return "the replay departed", and a
//! replay that silently continued past a divergence would produce a run that is neither the
//! recording nor an honest fresh run. The kernel's contract is to *stop*, and in a harness a panic
//! is how you stop.
//!
//! # Five-part statement
//!
//! *Guarantee:* with no `sim` feature, this module compiles to the calls it replaced; with `sim`
//! and an installed kernel, every read routed through it is recorded and replayed. *Assumptions:*
//! the kernel is installed on the thread that will read, and one thread per simulated node.
//! *Enforcing component:* [`wall_now_ms`] and the thread-local install. *Failure behaviour:* no
//! kernel installed under `sim` falls back to the real clock (so an un-instrumented test still
//! runs); a divergence panics. *Detecting tests:* this module's `tests`, under `--features sim`.
//! *Strength:* `SelfImposedPrevention` over this repository's own harness.

/// The real wall clock — the call this seam replaced, kept in one place.
#[cfg(not(feature = "sim"))]
#[inline]
pub fn wall_now_ms() -> u64 {
    unrecorded_wall_now_ms()
}

/// The wall clock where no kernel is installed: the real one, moved or held by a test. Both builds read it, so a test that
/// steps the clock compiles and holds in either.
#[inline]
fn unrecorded_wall_now_ms() -> u64 {
    #[cfg(any(test, feature = "test-support"))]
    {
        let pin = WALL_PIN_MS.with(|c| c.get());
        if pin != 0 {
            return pin;
        }
        let off = WALL_STEP_MS.with(|c| c.get());
        if off != 0 {
            return real_wall_now_ms().saturating_add_signed(off);
        }
    }
    real_wall_now_ms()
}

#[cfg(any(test, feature = "test-support"))]
thread_local! {
    static WALL_STEP_MS: std::cell::Cell<i64> = const { std::cell::Cell::new(0) };
    static WALL_PIN_MS: std::cell::Cell<u64> = const { std::cell::Cell::new(0) };
}

/// **Test only:** hold this thread's wall clock at `ms` (`None` lets it run again). Where a test must
/// stand exactly on a bound — one millisecond inside it, on it, one past it — a running clock moves
/// between the stamp and the read, and a step ([`step_wall_clock_for_test`]) moves with it. A pin wins
/// over a step. `Some(0)` is not a pin. Same reach as the step: a `#[tokio::test]`'s own thread.
#[cfg(any(test, feature = "test-support"))]
pub fn pin_wall_clock_for_test(ms: Option<u64>) {
    WALL_PIN_MS.with(|c| c.set(ms.unwrap_or(0)));
}

/// **Test only:** step this thread's wall clock by `ms` (negative is backwards) — what an NTP step
/// does to a node — until set back to 0. A `#[tokio::test]` runs its agents on the test thread, so
/// the step reaches them and no other test. A recording or a replay reads its kernel's clock, which this does not move.
#[cfg(any(test, feature = "test-support"))]
pub fn step_wall_clock_for_test(ms: i64) {
    WALL_STEP_MS.with(|c| c.set(ms));
}

#[inline]
fn real_wall_now_ms() -> u64 {
    use std::time::{SystemTime, UNIX_EPOCH};
    SystemTime::now().duration_since(UNIX_EPOCH).map(|d| d.as_millis() as u64).unwrap_or(0)
}

/// The monotonic clock, in nanoseconds since this process first read it.
///
/// **Not the wall clock, and the difference is a correctness property rather than a preference.**
/// Every site this replaces measures an *interval* — how long since the rate window opened, how long
/// since the last failure. `Instant` is monotonic, so a backwards NTP step cannot make an interval
/// negative or enormous; `SystemTime` gives no such guarantee. Routing these through `wall_now_ms`
/// would have been one function fewer and a new class of bug: a rate window that never expires, a
/// backoff that fires instantly.
///
/// `Instant` has no epoch, so the seam supplies one — the first read — which is exactly what
/// `Seams::mono_now_ns` already means by "since the run began".
#[cfg(not(feature = "sim"))]
#[inline]
pub fn mono_now_ns() -> u64 {
    real_mono_now_ns()
}

/// Where the monotonic clock starts counting, so that **a point before process start is
/// representable**.
///
/// `Instant` has this property and a bare "nanoseconds since we started" does not.
///
/// **The caller that originally motivated this no longer needs it.** `SignalLog::seed` reconstructs
/// an entry that arrived `age_ms` ago and is called at startup; it briefly used this clock, and now
/// uses `Instant` again (the public types went back, and `Instant::checked_sub` handles it
/// natively). The offset is kept because the property is still real for any future caller that
/// subtracts a window from a fresh reading — and because a clock whose zero is reachable is a
/// clamping bug waiting for its first user. Recorded rather than silently retained: this rationale
/// used to name `seed` as the reason, and that is no longer true.
///
/// A year of headroom, which is more than any configured window (`signal_window_secs` defaults to
/// 600 s) and leaves ~583 years of runtime before a `u64` of nanoseconds runs out. It is deliberately
/// not an epoch: these values are only ever compared with each other.
pub const MONO_ORIGIN_NS: u64 = 365 * 24 * 60 * 60 * 1_000_000_000;

#[inline]
fn real_mono_now_ns() -> u64 {
    static ORIGIN: std::sync::OnceLock<std::time::Instant> = std::sync::OnceLock::new();
    MONO_ORIGIN_NS + ORIGIN.get_or_init(std::time::Instant::now).elapsed().as_nanos() as u64
}

/// How long since a reading taken by [`mono_now_ns`] — the replacement for `Instant::elapsed`.
///
/// It exists so a call site reads the way it read before (`mono_since(t) < cooldown` against
/// `t.elapsed() < cooldown`); a conversion that made the surrounding code harder to follow would
/// have traded a real property for a testing one.
///
/// Saturating, because the readings are monotonic by construction and a replay supplies them from
/// the trace — "earlier is actually later" cannot happen, and saturating is how that is spelled.
/// A wrapping subtraction would express the same impossibility as *five centuries elapsed*, which a
/// cooldown would read as long expired.
#[inline]
pub fn mono_since(earlier_ns: u64) -> std::time::Duration {
    mono_between(earlier_ns, mono_now_ns())
}

/// How long since `at` — the kernel-owned replacement for `Instant::elapsed()`.
///
/// # Why this exists beside [`mono_since`]
///
/// `mono_since` needs its argument to be a seam reading, which means the *stored type* has to
/// change wherever it is used. For a public field like `CoreCtx::peers` that is an API break, and
/// the break buys nothing: **what a replay must reproduce is the decision, not the representation.**
/// Every staleness question is "how long since this", so recording *that* is sufficient — the
/// `Instant` itself never needs to be reproduced, only the interval derived from it.
///
/// So the map keeps real `Instant`s, and every read of their age goes through here. Under a kernel
/// the duration comes from the trace; without one it is `at.elapsed()` and nothing has changed.
#[cfg(not(feature = "sim"))]
#[inline]
pub fn mono_elapsed(at: &std::time::Instant) -> std::time::Duration {
    at.elapsed()
}

/// How long since `at`, through the kernel. See the no-`sim` arm for why the interval is recorded
/// rather than the instant.
#[cfg(feature = "sim")]
pub fn mono_elapsed(at: &std::time::Instant) -> std::time::Duration {
    std::time::Duration::from_nanos(installed::with_seams(
        || at.elapsed().as_nanos() as u64,
        |s| s.mono_now_ns(),
    ))
}

/// An `Instant` to *store* — the kernel-owned replacement for `Instant::now()` at a site that keeps
/// a real `Instant` in a public field (a `CatalogObservation::observed_at`, a peer's last-seen).
///
/// Deliberately identical in both arms: per [`mono_elapsed`], **what a replay must reproduce is
/// the decision, not the representation** — the instant itself is never compared or read except
/// through `mono_elapsed` / `mono_before` / `mono_span`, which are where the kernel supplies the
/// interval. This function exists so the construction site is the seam's, not the caller's: the
/// static check (`scripts/check-sim-seams.sh`) then sees no `Instant::now` outside this file, and
/// the invariant *every read of an instant's age goes through the seam* is the one a reviewer has
/// to check, at the read sites, rather than a count of constructions.
#[inline]
pub fn mono_instant() -> std::time::Instant {
    std::time::Instant::now()
}

/// Has `a` not yet reached `b`? — the kernel-owned replacement for `a < b` on two `Instant`s.
///
/// # Why a comparison needs a seam at all
///
/// [`mono_elapsed`] covers "how old is this", but three decisions compare two stamps the process
/// took at different moments — suppression expiry, the sender-log trim cutoff, and peer eviction.
/// Both sides are real `Instant`s, so a replay that re-took them would compare *its own* elapsed
/// wall time, not the recording's, and reach a different answer.
///
/// Recording the **verdict** fixes that without touching the stored type: the boolean is what the
/// code branches on, so the boolean is what the kernel owns. The same principle as everywhere else
/// in this module — reproduce the decision, not the representation.
#[cfg(not(feature = "sim"))]
#[inline]
pub fn mono_before(a: &std::time::Instant, b: &std::time::Instant) -> bool {
    a < b
}

/// Has `a` not yet reached `b`, through the kernel?
#[cfg(feature = "sim")]
pub fn mono_before(a: &std::time::Instant, b: &std::time::Instant) -> bool {
    installed::with_seams(|| u64::from(a < b), |s| s.mono_now_ns()) != 0
}

/// The interval between two `Instant`s the caller already holds — the kernel-owned replacement for
/// `Instant::duration_since`.
///
/// Same argument as [`mono_elapsed`]: the decision depends on the interval, so the interval is what
/// the kernel owns. Saturating, exactly as `duration_since` is.
#[cfg(not(feature = "sim"))]
#[inline]
pub fn mono_span(earlier: &std::time::Instant, later: &std::time::Instant) -> std::time::Duration {
    later.saturating_duration_since(*earlier)
}

/// The interval between two `Instant`s, through the kernel.
#[cfg(feature = "sim")]
pub fn mono_span(earlier: &std::time::Instant, later: &std::time::Instant) -> std::time::Duration {
    std::time::Duration::from_nanos(installed::with_seams(
        || later.saturating_duration_since(*earlier).as_nanos() as u64,
        |s| s.mono_now_ns(),
    ))
}

/// The interval between two readings from [`mono_now_ns`] — the replacement for
/// `Instant::duration_since`, for the callers that are handed both ends.
///
/// Saturating for the same reason [`mono_since`] is, and it matches what it replaced:
/// `Instant::duration_since` also saturates to zero rather than panicking when the arguments are
/// the wrong way round.
#[inline]
pub fn mono_between(earlier_ns: u64, later_ns: u64) -> std::time::Duration {
    std::time::Duration::from_nanos(later_ns.saturating_sub(earlier_ns))
}

#[cfg(feature = "sim")]
pub(crate) mod installed {
    use mycelium_sim::{Kernel, Seams, Sources};
    use std::cell::RefCell;

    /// One simulated node's kernel, for this thread.
    pub struct SimContext {
        /// The kernel doing the recording or the checking.
        pub kernel:  Kernel,
        /// Where recorded values come from.
        pub sources: Sources,
        /// Which node these reads belong to.
        pub node:    String,
        /// Bytes written per file, so an effect's request can carry *where* as well as *what*.
        /// An append landing at a different position is a different effect even with the same bytes.
        pub offsets: std::collections::HashMap<String, u64>,
    }

    thread_local! {
        static CTX: RefCell<Option<SimContext>> = const { RefCell::new(None) };
        /// Set by [`super::pause_clock_for_replay`]: this thread's replay may honour each recorded
        /// wait on tokio's paused clock instead of yielding once. See that function for why the
        /// two facts are set together rather than separately.
        static CLOCK_PAUSED: std::cell::Cell<bool> = const { std::cell::Cell::new(false) };
        /// This thread's kernel's epoch ([`super::kernel_epoch`]): 0 with none installed.
        static EPOCH: std::cell::Cell<u64> = const { std::cell::Cell::new(0) };
    }

    /// The last epoch handed to an installed kernel, process-wide, so no two installs share one.
    static LAST_EPOCH: std::sync::atomic::AtomicU64 = std::sync::atomic::AtomicU64::new(0);

    /// Install a kernel for this thread. Replaces any previous one and returns it.
    pub fn install(ctx: SimContext) -> Option<SimContext> {
        EPOCH.with(|e| e.set(LAST_EPOCH.fetch_add(1, std::sync::atomic::Ordering::Relaxed) + 1));
        BOUNDS.with(|b| b.borrow_mut().clear());
        CTX.with(|c| c.borrow_mut().replace(ctx))
    }

    thread_local! {
        /// How many [`Deadline`](super::Deadline)s each site has made under this thread's kernel.
        static BOUNDS: RefCell<std::collections::HashMap<String, u64>> = RefCell::new(Default::default());
    }

    /// `site`, numbered by its use in this run.
    pub fn numbered(site: String) -> String {
        BOUNDS.with(|b| {
            let mut made = b.borrow_mut();
            let n = made.entry(site.clone()).or_insert(0);
            *n += 1;
            format!("{site}#{n}")
        })
    }

    pub fn epoch() -> u64 {
        EPOCH.with(|e| e.get())
    }

    /// Remove and return this thread's kernel — how a test reads the trace back. Also disarms the
    /// paused-clock replay: the kernel and the clock discipline arrive together and leave together,
    /// so a later test on this thread cannot inherit half of it.
    pub fn take() -> Option<SimContext> {
        set_clock_paused(false);
        EPOCH.with(|e| e.set(0));
        CTX.with(|c| c.borrow_mut().take())
    }

    pub fn set_clock_paused(paused: bool) {
        CLOCK_PAUSED.with(|p| p.set(paused));
    }

    /// May a replayed wait advance tokio's paused clock on this thread?
    pub fn clock_paused() -> bool {
        CLOCK_PAUSED.with(|p| p.get())
    }

    /// Put a storage effect through the kernel, and return the outcome the kernel decides.
    ///
    /// **The effect really happens in both modes**, and the caller has already performed it when it
    /// calls this. In `Record` the kernel writes down what happened; in `Replay` it checks the
    /// request against the recorded one and hands back the *recorded* outcome, which is how an
    /// injected fault replays as a fault rather than as whatever the replay's disk did.
    ///
    /// # Why the effect is not suppressed in replay (item 6 PR 4)
    ///
    /// It used to be: a write's bytes are its request, so the kernel already knows them and the
    /// write looked redundant. That reasoning has a hole, and the WAL/snapshot scenario is standing
    /// in it — **a run that reads its own writes**. `do_snapshot` reads the WAL tail that
    /// `wal_append` wrote earlier in the same run; the bundle's `initial/` image restores the state
    /// *before* the run, so with the write suppressed the tail read comes back empty and the replay
    /// diverges against its own recording. Found by replaying the scenario, which is what PR 4 is
    /// for.
    ///
    /// Performing it is also the model this module already documents for reads — *"in replay the
    /// read really happens, against the restored state"*. The restored state simply has to include
    /// what this run wrote. A replay runs against its own directory, so there is nothing to
    /// double-apply.
    pub fn kernel_fs(file: &str, op: &str, bytes: &[u8], sync: bool, ok: bool, err: &str)
        -> Result<(), String>
    {
        CTX.with(|c| {
            let mut guard = c.borrow_mut();
            // No kernel: the seam is the call it replaced, **errors included**. This arm used to
            // answer `Ok(())` before looking at the outcome, so under `--features sim` with no
            // kernel installed a failed write, rename or sync reported success — a snapshot
            // "succeeded" over `EISDIR`, and tests that pass in every other build failed only there
            // (the adversarial review's follow-up on #584).
            let Some(ctx) = guard.as_mut() else {
                return if ok { Ok(()) } else { Err(err.to_string()) };
            };
            let offset = *ctx.offsets.get(file).unwrap_or(&0);
            let observed = if ok {
                mycelium_sim::FsOutcome::Ok(bytes.len())
            } else {
                mycelium_sim::FsOutcome::Err(err.to_string())
            };
            let mut seams = Seams::new(&mut ctx.kernel, &mut ctx.sources, &ctx.node);
            let decided = match seams.fs(file, op, bytes, offset, sync, || observed) {
                Ok(o) => o,
                Err(d) => panic!("{d}"),
            };
            match decided {
                mycelium_sim::FsOutcome::Ok(n) | mycelium_sim::FsOutcome::Short(n) => {
                    *ctx.offsets.entry(file.to_string()).or_insert(0) += n as u64;
                    Ok(())
                }
                mycelium_sim::FsOutcome::Err(e) => Err(e),
            }
        })
    }

    /// Ask the kernel what should happen to this effect, **before it happens**.
    ///
    /// `None` means "no kernel, or we are recording" — the caller performs the effect and then
    /// reports it with [`kernel_fs`]. `Some(outcome)` means a replay has already decided, and the
    /// caller performs the effect **only if that outcome is `Ok`**.
    ///
    /// # Why the order matters (item 6 PR 4, the fault sweep)
    ///
    /// The two modes genuinely need opposite orders. Recording *must* act first, because the real
    /// outcome is the thing being written down. Replay *must* decide first, or an injected fault
    /// cannot prevent anything: a recorded `Err` applied after the fact would report a failed rename
    /// that had already renamed, and a sweep built on that would be testing a fiction.
    ///
    /// So a fault is not a lie told to the caller — it is an effect that does not happen.
    pub fn planned_fs(file: &str, op: &str, bytes: &[u8], sync: bool)
        -> Option<Result<(), String>>
    {
        CTX.with(|c| {
            let mut guard = c.borrow_mut();
            let ctx = guard.as_mut()?;
            if ctx.kernel.mode() != mycelium_sim::Mode::Replay {
                return None;
            }
            let offset = *ctx.offsets.get(file).unwrap_or(&0);
            let mut seams = Seams::new(&mut ctx.kernel, &mut ctx.sources, &ctx.node);
            let decided = match seams.fs(file, op, bytes, offset, sync, || unreachable!(
                "replay never produces an outcome; it reads the recorded one"
            )) {
                Ok(o) => o,
                Err(d) => panic!("{d}"),
            };
            Some(match decided {
                mycelium_sim::FsOutcome::Ok(n) | mycelium_sim::FsOutcome::Short(n) => {
                    *ctx.offsets.entry(file.to_string()).or_insert(0) += n as u64;
                    Ok(())
                }
                mycelium_sim::FsOutcome::Err(e) => Err(e),
            })
        })
    }

    /// Which mode the installed kernel is in, or `None` when there is no kernel.
    pub fn mode() -> Option<mycelium_sim::Mode> {
        CTX.with(|c| c.borrow().as_ref().map(|ctx| ctx.kernel.mode()))
    }

    /// The channel seam's name for [`mode`].
    pub fn chan_mode() -> Option<mycelium_sim::Mode> {
        mode()
    }

    /// Write down that a wait (`op` = `sleep` or `tick`) of `requested_ms` elapsed, and advance the
    /// simulated clocks by it.
    pub fn timer_record(op: &'static str, stream: &str, requested_ms: u64) {
        CTX.with(|c| {
            let mut guard = c.borrow_mut();
            let Some(ctx) = guard.as_mut() else { return };
            let mut seams = Seams::new(&mut ctx.kernel, &mut ctx.sources, &ctx.node);
            if let Err(d) = seams.timer(op, stream, requested_ms, || requested_ms) {
                panic!("{d}");
            }
        });
    }

    /// The effective duration the recording gave this wait, applied to the simulated clocks.
    pub fn timer_replay(op: &'static str, stream: &str, requested_ms: u64) -> u64 {
        CTX.with(|c| {
            let mut guard = c.borrow_mut();
            let Some(ctx) = guard.as_mut() else { return requested_ms };
            let mut seams = Seams::new(&mut ctx.kernel, &mut ctx.sources, &ctx.node);
            match seams.timer(op, stream, requested_ms, || unreachable!(
                "replay never produces a duration; it reads the recorded one"
            )) {
                Ok(v) => v,
                Err(d) => panic!("{d}"),
            }
        })
    }

    /// [`timer_replay`], unless the next recorded choice is a different request: `None` — not yet.
    pub fn timer_replay_if_next(op: &'static str, stream: &str, requested_ms: u64) -> Option<u64> {
        CTX.with(|c| {
            let mut guard = c.borrow_mut();
            let Some(ctx) = guard.as_mut() else { return Some(requested_ms) };
            let mut seams = Seams::new(&mut ctx.kernel, &mut ctx.sources, &ctx.node);
            match seams.timer_if_next(op, stream, requested_ms) {
                Ok(v) => v,
                Err(d) => panic!("{d}"),
            }
        })
    }

    /// The request of this node's next recorded timer choice on `stream`, past other streams' choices — what
    /// a loop the stop raced did next (#913). `None` with no kernel, while recording, or with nothing left.
    pub fn next_own_timer(stream: &str) -> Option<String> {
        CTX.with(|c| {
            let guard = c.borrow();
            let ctx = guard.as_ref()?;
            ctx.kernel.next_own(Some(&ctx.node), mycelium_sim::trace::ChoiceKind::Timer, stream)?.map(|rec| rec.request.clone())
        })
    }

    /// The next recorded choice, whosever it is, as its line in the trace.
    pub fn next_line() -> Option<String> {
        CTX.with(|c| c.borrow().as_ref().and_then(|ctx| ctx.kernel.trace().entries().get(ctx.kernel.position()).map(|rec| rec.to_line())))
    }

    /// Where in the trace this node's next recorded timer choice on `stream` stands.
    pub fn own_timer_at(stream: &str) -> Option<u64> {
        CTX.with(|c| {
            let guard = c.borrow();
            let ctx = guard.as_ref()?;
            ctx.kernel.next_own(Some(&ctx.node), mycelium_sim::trace::ChoiceKind::Timer, stream)?.map(|rec| rec.seq)
        })
    }

    /// Whether a replay's next recorded choice is a wait that ran out ([`timeout_nth`](super::timeout_nth)).
    pub fn next_is_a_timeout() -> bool {
        CTX.with(|c| {
            let guard = c.borrow();
            let Some(ctx) = guard.as_ref() else { return false };
            ctx.kernel.mode() == mycelium_sim::Mode::Replay
                && ctx.kernel.trace().entries().get(ctx.kernel.position())
                    .is_some_and(|next| next.kind == mycelium_sim::trace::ChoiceKind::Timer && next.request.starts_with("timeout("))
        })
    }

    /// How many decisions the installed kernel has made — the arbiter's progress gauge.
    pub fn position() -> usize {
        CTX.with(|c| c.borrow().as_ref().map(|ctx| ctx.kernel.position()).unwrap_or(0))
    }

    /// Write down what a bounded send actually did.
    pub fn chan_record(stream: &str, verdict: &str) {
        CTX.with(|c| {
            let mut guard = c.borrow_mut();
            let Some(ctx) = guard.as_mut() else { return };
            let mut seams = Seams::new(&mut ctx.kernel, &mut ctx.sources, &ctx.node);
            if let Err(d) = seams.chan(stream, "try_send", || verdict.to_string()) {
                panic!("{d}");
            }
        });
    }

    /// Write down how many messages a drain took past the one that started it (only when it took
    /// any: see [`super::chan_drain`]).
    pub fn drain_record(stream: &str, taken: usize) {
        CTX.with(|c| {
            let mut guard = c.borrow_mut();
            let Some(ctx) = guard.as_mut() else { return };
            let mut seams = Seams::new(&mut ctx.kernel, &mut ctx.sources, &ctx.node);
            if let Err(d) = seams.chan(stream, "drain", || taken.to_string()) {
                panic!("{d}");
            }
        });
    }

    /// How many messages the recording's drain took here: the recorded count when the next choice
    /// is this drain, and 0 when it is not (a drain that took nothing recorded nothing).
    pub fn drain_replay(stream: &str) -> usize {
        CTX.with(|c| {
            let mut guard = c.borrow_mut();
            let Some(ctx) = guard.as_mut() else { return 0 };
            if ctx.kernel.next_is(Some(&ctx.node), mycelium_sim::trace::ChoiceKind::Chan, stream, "drain") != Some(true) {
                return 0;
            }
            let mut seams = Seams::new(&mut ctx.kernel, &mut ctx.sources, &ctx.node);
            match seams.chan(stream, "drain", || unreachable!("replay reads the recorded count")) {
                Ok(v) => v.parse().unwrap_or_else(|_| panic!("replay diverged at chan {stream}/drain: an unreadable recorded count {v:?}")),
                Err(d) => panic!("{d}"),
            }
        })
    }

    /// The verdict the recording gave this send.
    pub fn chan_replay(stream: &str) -> String {
        CTX.with(|c| {
            let mut guard = c.borrow_mut();
            let Some(ctx) = guard.as_mut() else { return String::new() };
            let mut seams = Seams::new(&mut ctx.kernel, &mut ctx.sources, &ctx.node);
            match seams.chan(stream, "try_send", || unreachable!()) {
                Ok(v) => v,
                Err(d) => panic!("{d}"),
            }
        })
    }

    /// Route one read through the kernel, or fall back to the real source when none is installed.
    ///
    /// The fallback matters: most tests in this repository do not install a kernel, and they must
    /// keep working unchanged. An un-instrumented test under `--features sim` reads the real clock,
    /// exactly as it always did.
    pub fn with_seams<T>(
        fallback: impl FnOnce() -> T,
        f: impl FnOnce(&mut Seams<'_>) -> Result<T, mycelium_sim::Divergence>,
    ) -> T {
        CTX.with(|c| {
            let mut guard = c.borrow_mut();
            let Some(ctx) = guard.as_mut() else { return fallback() };
            let mut seams = Seams::new(&mut ctx.kernel, &mut ctx.sources, &ctx.node);
            match f(&mut seams) {
                Ok(v) => v,
                // A clock read cannot return "the replay departed", and continuing past a
                // divergence yields a run that is neither the recording nor an honest fresh one.
                Err(d) => panic!("{d}"),
            }
        })
    }
}

#[cfg(feature = "sim")]
pub use installed::{install, take, SimContext};

/// **Which kernel this thread runs under**: 0 when none is installed (every shipped build, and any test that installs
/// none), otherwise a number no other install in this process has had. Process-wide state a recorded run depends on —
/// a companion's last fresh id base (ER3-F1) — is kept per epoch, so a kernel installed after another starts from what
/// a new process would, and a replay in the same test binary as its recording draws and decides as the recording did.
#[cfg(not(feature = "sim"))]
#[inline]
pub fn kernel_epoch() -> u64 {
    0
}

/// **Which kernel this thread runs under** — see the build without `sim`.
#[cfg(feature = "sim")]
#[inline]
pub fn kernel_epoch() -> u64 {
    installed::epoch()
}

/// The wall clock, through the kernel.
#[cfg(feature = "sim")]
#[inline]
pub fn wall_now_ms() -> u64 {
    installed::with_seams(unrecorded_wall_now_ms, |s| s.wall_now_ms())
}

/// The monotonic clock, through the kernel. See the no-`sim` arm for why it is separate from
/// [`wall_now_ms`] — the two are different clocks, and a trace that merged them would be unreadable.
#[cfg(feature = "sim")]
#[inline]
pub fn mono_now_ns() -> u64 {
    installed::with_seams(real_mono_now_ns, |s| s.mono_now_ns())
}

// ── Timers ───────────────────────────────────────────────────────────────────────────────────
//
// Inventory §2.3: a fixed sleep inside protocol logic is *a schedule the kernel must explore* —
// 0, exact, and longer than the sleep. The one whose duration is a correctness assumption is the
// 1 s "let the winning commit converge" after `distributed_lock`'s optimistic commit; the D4 audit
// could only *model* that path, because this seam did not exist to replay it.
//
// What a replay reproduces is the decision — "this wait elapsed, and time is now later by D" —
// not the waiting. So a replayed sleep never wall-waits: the kernel supplies D, the simulated
// clocks advance by D, and the task yields once so the await point that was there is still there.
//
// What this seam does NOT yet give is the exploration itself. An authored D is honoured by the
// timer, but in exact replay the clock reads that follow are supplied from the trace as well, so
// they still say what the recording said. Re-deriving them is scenario replay — the inventory's
// third mode — and the kernel has two. The test that pins this boundary was first written as the
// claim, and failed; it now asserts both halves.

/// Sleep, without the kernel — the call this seam replaced.
#[cfg(not(feature = "sim"))]
#[inline]
pub async fn sleep_ms(_stream: &str, ms: u64) {
    tokio::time::sleep(std::time::Duration::from_millis(ms)).await;
}

/// Arm the **scheduler seam's first arm** (item 6, 2026-09-19): pause tokio's clock and let every
/// replayed wait on this thread be taken *on that clock* instead of collapsing to one yield.
///
/// # Why this exists
///
/// A single task's effects replay without it; a whole node's do not. Two tasks that both wait —
/// the membership governor's jitter and a consensus round's defer — resume in whatever order the
/// runtime picks, because the kernel supplies *results* to requests the code makes and never
/// decides which task makes the next request. Yielding once discards the one fact that ordered
/// them: how long each was waiting. On a paused clock a wait is ordering information again, and
/// tokio advances to the nearest deadline when the runtime is idle, so the replay still never
/// spends wall time.
///
/// # Why one call and not two
///
/// The pause and the arming must agree. Pausing without arming leaves replays yielding while the
/// clock stands still — every wait collapses to the same instant, which is worse than not pausing.
/// Arming without pausing makes each replayed wait a *real* one, and a replay that sleeps for the
/// recorded durations is just a slow rerun. Neither half is useful alone, so neither is offered
/// alone.
///
/// # What it requires, and what it does not fix
///
/// A `current_thread` runtime (tokio's clock control panics on a multi-threaded one), and a
/// recording taken on one. Anything whose order came from *outside* the executor — real peers, real
/// sockets — is untouched: that is the network seam, and it is a record of its own
/// (`docs/design/replay-nondeterminism-inventory.md` §3.1).
#[cfg(feature = "sim")]
pub fn pause_clock_for_replay() {
    tokio::time::pause();
    installed::set_clock_paused(true);
}

/// Undo [`pause_clock_for_replay`] — resume tokio's clock and disarm the replay arms.
///
/// Paired with it, and for one situation: a test that replays the same trace **twice** on one
/// runtime — once armed, to show the recorded interleaving is reproduced, and once unarmed, to show
/// that it is the arm doing it. Without a resume the second run inherits a paused clock it did not
/// ask for, and the plant would be measuring something else.
///
/// Call it only after a [`pause_clock_for_replay`] on the same runtime: tokio's `resume` panics on
/// a clock that is already running. (Taking the kernel disarms the replay arms but cannot resume
/// the clock, which belongs to the runtime rather than to the thread's kernel — so this is
/// deliberately a separate call and not part of `take`.)
#[cfg(feature = "sim")]
pub fn resume_clock_after_replay() {
    installed::set_clock_paused(false);
    tokio::time::resume();
}

/// Sleep, through the kernel.
///
/// `Record` really sleeps — the production code runs for real, and unseamed timers elsewhere still
/// see real time pass — and writes down that the wait elapsed. `Replay` does not spend wall time:
/// the recorded effective duration advances the simulated clocks, and then either the task yields
/// once (the await point stays, the wall wait goes) or — with [`pause_clock_for_replay`] armed —
/// the wait is *taken on tokio's paused clock*, which keeps this task's wait ordered against every
/// other task's. A request that differs from the recording is a divergence.
///
/// One thread per simulated node, the module's standing assumption: the kernel is a thread-local,
/// and a sleep that resumed on another thread would find no kernel there.
#[cfg(feature = "sim")]
pub async fn sleep_ms(stream: &str, ms: u64) {
    match installed::mode() {
        None => tokio::time::sleep(std::time::Duration::from_millis(ms)).await,
        Some(mycelium_sim::Mode::Record) => {
            tokio::time::sleep(std::time::Duration::from_millis(ms)).await;
            installed::timer_record("sleep", stream, ms);
        }
        Some(mycelium_sim::Mode::Replay) => replay_timer("sleep", stream, ms).await,
    }
}

/// Wait for `fut`, at most `ms`: `None` when the bound ran out first. The wait is the `nth` of its queue, and has two
/// stages: `streams[0]` until `handed` is set, `streams[1]` after.
///
/// What a recording holds is the **outcome**, not the timer: a wait that was answered writes nothing, and one that ran out
/// writes `timeout(ms)` on its stage's stream and its number (`wal/answer#7`). So a replay knows at the start of a wait which
/// it was. One that ran out runs out again, at its place in the trace, however prompt the replaying machine: with nothing
/// handed over if the recording handed nothing, and with its answer thrown away if it handed over. Any other is waited for,
/// however long it takes. What this cannot do is hold a **synchronous** choice of another task (a clock reading, a draw)
/// back to its place behind a timeout; the file and drain seams and a snapshot's own clock readings, which can wait, do (`after_a_timeout`).
#[cfg(not(feature = "sim"))]
#[inline]
pub async fn timeout_nth<F: std::future::Future>(
    _streams: [&str; 2], _nth: u64, ms: u64, _handed: &std::sync::atomic::AtomicBool, fut: F,
) -> Option<F::Output> {
    tokio::time::timeout(std::time::Duration::from_millis(ms), fut).await.ok()
}

/// [`timeout_nth`], through the kernel.
#[cfg(feature = "sim")]
pub async fn timeout_nth<F: std::future::Future>(
    streams: [&str; 2], nth: u64, ms: u64, handed: &std::sync::atomic::AtomicBool, fut: F,
) -> Option<F::Output> {
    if ran_out_when_recorded(streams[0], nth, ms).await {
        return None;
    }
    let after_hand_over = format!("{}#{nth}", streams[1]);
    if installed::next_own_timer(&after_hand_over).is_some() {
        // The recording's writer got the record: give it to this one, and wait for the place, not the answer.
        let given = async { let _ = fut.await; std::future::pending::<()>().await };
        tokio::select! { biased; () = given => {}, () = timeout_turn(&after_hand_over, ms) => {} }
        return None;
    }
    if matches!(installed::mode(), Some(mycelium_sim::Mode::Replay)) {
        return Some(fut.await);
    }
    let out = tokio::time::timeout(std::time::Duration::from_millis(ms), fut).await.ok();
    if out.is_none() {
        let stage = usize::from(handed.load(std::sync::atomic::Ordering::Relaxed));
        record_timeout(streams[stage], nth, ms);
    }
    out
}

/// Whether the recording being replayed had the `nth` wait on `stream` run out; if so, resolves at its place in the trace,
/// which it takes. `false` at once outside a replay. For a wait that begins by looking whether it must wait at all.
#[cfg(not(feature = "sim"))]
#[inline]
pub async fn ran_out_when_recorded(_stream: &str, _nth: u64, _ms: u64) -> bool {
    false
}

/// [`ran_out_when_recorded`], through the kernel.
#[cfg(feature = "sim")]
pub async fn ran_out_when_recorded(stream: &str, nth: u64, ms: u64) -> bool {
    let own = format!("{stream}#{nth}");
    // `None` while recording and with no kernel.
    if installed::next_own_timer(&own).is_none() {
        return false;
    }
    timeout_turn(&own, ms).await;
    true
}

/// Write down that the `nth` wait on `stream` ran out.
#[cfg(feature = "sim")]
fn record_timeout(stream: &str, nth: u64, ms: u64) {
    if matches!(installed::mode(), Some(mycelium_sim::Mode::Record)) {
        installed::timer_record("timeout", &format!("{stream}#{nth}"), ms);
    }
}

/// How many milliseconds a replay waits for a recorded timeout's place, or behind one, with nothing else moving, before it
/// asks out of turn and diverges by name. Generous: what is in between is this machine's disk.
#[cfg(feature = "sim")]
const TIMEOUT_TURN_MS: u32 = 20_000;

/// Take a recorded timeout when it is the next choice.
#[cfg(feature = "sim")]
async fn timeout_turn(own: &str, ms: u64) {
    let (mut at, mut still) = (installed::position(), 0u32);
    while installed::timer_replay_if_next("timeout", own, ms).is_none() {
        tokio::time::sleep(std::time::Duration::from_millis(1)).await;
        let now = installed::position();
        still = if now == at { still + 1 } else { 0 };
        at = now;
        if still > TIMEOUT_TURN_MS {
            let _ = installed::timer_replay("timeout", own, ms); // diverges, naming both sides
            return;
        }
    }
}

/// Nothing to wait for without a kernel.
#[cfg(not(feature = "sim"))]
#[inline]
pub(crate) async fn after_a_timeout() {}

/// Wait while the replay's next recorded choice is a timeout: in the recording the caller's effect finished after it, on a
/// machine slower than this one. Only a timeout is waited for; any other choice out of turn is a divergence, as before.
#[cfg(feature = "sim")]
pub(crate) async fn after_a_timeout() {
    let mut still = 0u32;
    while installed::next_is_a_timeout() && still < TIMEOUT_TURN_MS {
        tokio::time::sleep(std::time::Duration::from_millis(1)).await;
        still += 1;
    }
}

/// How a replayed wait is taken.
///
/// **Unarmed** (every replay before the scheduler seam's first arm): check the request against the
/// trace, then yield once. The await point survives, the wall wait goes, and the order of requests
/// is the order tasks *entered* their waits.
///
/// **Armed** ([`pause_clock_for_replay`]): take the wait on the paused clock first, then check. The
/// order matters and the two arms must agree on what it is — and `Record` writes its entry *after*
/// the wait, so a recording's order is the order waits **completed**. Checking on entry would order
/// the replay by when each task started waiting instead, which is a different sequence whenever two
/// waits overlap: exactly the case this arm exists for. (Found by its own test: the 50 ms task,
/// spawned first, checked in first on replay while the recording had the 10 ms task first.)
///
/// The wait taken is the **nominal** duration the caller asked for, not the kernel's effective one,
/// because the effective value is only knowable by consuming the trace entry — which is the check
/// itself. In an exact replay the code requests what it requested when recording, so the ordering
/// is reproduced; a kernel that *rewrote* a duration is authoring a different schedule, and that is
/// scenario replay rather than exact replay.
/// The second arm (zero-gaps Z5): a wait that completed is not necessarily the *next* recorded
/// choice — two ticks due at the same paused instant complete in whatever order tokio polls them,
/// and the recording fixed one. So a wait that is not next **waits its turn**: it yields while
/// other tasks make progress (the kernel's position moves), and asks again. When nothing moves for
/// [`ARBITER_STALL_ROUNDS`] rounds the recorded next choice is one this run will never make, and the
/// ordinary check runs to panic with both sides named. Every few rounds the wait is a 1 ms paused
/// sleep rather than a yield, so a runtime whose only other tasks are asleep can auto-advance.
#[cfg(feature = "sim")]
const ARBITER_STALL_ROUNDS: u32 = 4_096;

#[cfg(feature = "sim")]
async fn wait_turn(op: &'static str, stream: &str, nominal_ms: u64) {
    let mut last = installed::position();
    let mut stalled = 0u32;
    loop {
        if installed::timer_replay_if_next(op, stream, nominal_ms).is_some() {
            return;
        }
        let now = installed::position();
        if now != last {
            last = now;
            stalled = 0;
        } else {
            stalled += 1;
        }
        if stalled > ARBITER_STALL_ROUNDS {
            // Not next, and nothing else is moving: the recorded choice is not coming. Diverge.
            let _ = installed::timer_replay(op, stream, nominal_ms);
            return;
        }
        if stalled % 64 == 63 {
            tokio::time::sleep(std::time::Duration::from_millis(1)).await;
        } else {
            tokio::task::yield_now().await;
        }
    }
}

#[cfg(feature = "sim")]
async fn replay_timer(op: &'static str, stream: &str, nominal_ms: u64) {
    if installed::clock_paused() {
        tokio::time::sleep(std::time::Duration::from_millis(nominal_ms)).await;
        wait_turn(op, stream, nominal_ms).await;
    } else {
        let _effective_ms = installed::timer_replay(op, stream, nominal_ms);
        tokio::task::yield_now().await;
    }
}

// The second arm: periodic ticks (inventory §2.3, row 2 — "periodic loops → timer seam").
//
// What a replay reproduces is that *a tick fired*, and how much simulated time it stood for. The
// nominal schedule is the decision: the first tick is immediate (tokio's contract, and every loop
// here relies on it), every later one is one period. A delayed real tick under `Skip` is still one
// tick, so the recording says one period — the kernel's world reads the schedule the loop was
// written against, not the wall's jitter. *When* a replayed tick returns under a paused clock is
// tokio's deadline rule, missed-tick behaviour included ([`next_deadline`], ER45). The stream is owned, not `&'static`: a loop that runs per
// kind needs a name per kind (stream identity per destination), built once at construction.

/// A periodic tick, without the kernel — `tokio::time::interval` with the requested missed-tick
/// behaviour, and nothing else.
#[cfg(not(feature = "sim"))]
pub struct Ticker {
    inner: tokio::time::Interval,
}

/// A periodic tick, without the kernel.
#[cfg(not(feature = "sim"))]
#[inline]
pub fn interval_ms(
    _stream: impl Into<String>,
    period_ms: u64,
    missed: tokio::time::MissedTickBehavior,
) -> Ticker {
    // `interval` panics on a zero period; a caller that asked for one meant "as fast as possible".
    let mut inner = tokio::time::interval(std::time::Duration::from_millis(period_ms.max(1)));
    inner.set_missed_tick_behavior(missed);
    Ticker { inner }
}

#[cfg(not(feature = "sim"))]
impl Ticker {
    /// Wait for the next tick.
    #[inline]
    pub async fn tick(&mut self) {
        self.inner.tick().await;
    }

    /// Defer the next tick to `ms` from now; the period resumes after it.
    #[inline]
    pub fn reset_after_ms(&mut self, ms: u64) {
        self.inner.reset_after(std::time::Duration::from_millis(ms));
    }
}

/// A periodic tick, through the kernel.
#[cfg(feature = "sim")]
pub struct Ticker {
    inner: tokio::time::Interval,
    stream: String,
    period_ms: u64,
    first: bool,
    /// A deferral requested by `reset_after_ms`: the next tick's nominal wait, once.
    deferred_ms: Option<u64>,
    /// What a late tick does to the next deadline — the behaviour the caller asked of `inner`, which a
    /// replay under a paused clock does not poll and so must apply itself.
    missed: tokio::time::MissedTickBehavior,
    /// Replay under a paused clock keeps **tokio's deadlines** (zero-gaps Z5; engineering review ER45): the
    /// next deadline, anchored at the ticker's **creation** as `tokio::time::interval` anchors it, and moved
    /// after each tick by [`next_deadline`] — the grid under `Burst`, one period from a late tick under
    /// `Delay`, the next grid point after it under `Skip`. Until ER45 it was anchored at the first poll and
    /// always advanced one period, so 22 of the 23 production tickers (`Skip` or `Delay`) replayed their
    /// ticks at times the recording never had.
    next_due: tokio::time::Instant,
}

/// The deadline after a tick that fell due at `due` and was taken at `now` — `tokio::time::Interval`'s rule,
/// copied so a replay that does not poll the interval moves its deadline as the recording's interval did. A
/// tick taken within 5 ms of its deadline is on time (tokio's own tolerance) and the next is one period on;
/// a later one follows the missed-tick behaviour.
#[cfg(feature = "sim")]
fn next_deadline(
    missed: tokio::time::MissedTickBehavior,
    due: tokio::time::Instant,
    now: tokio::time::Instant,
    period: std::time::Duration,
) -> tokio::time::Instant {
    use tokio::time::MissedTickBehavior;
    if now <= due + std::time::Duration::from_millis(5) {
        return due + period;
    }
    match missed {
        MissedTickBehavior::Delay => now + period,
        MissedTickBehavior::Skip => {
            let late = (now - due).as_nanos() % period.as_nanos().max(1);
            now + period - std::time::Duration::from_nanos(late as u64)
        }
        // `Burst`, and anything tokio adds later: the grid.
        _ => due + period,
    }
}

/// A periodic tick, through the kernel. `stream` must be distinct per loop — two loops on one
/// stream would hand each other their ticks on replay.
#[cfg(feature = "sim")]
pub fn interval_ms(
    stream: impl Into<String>,
    period_ms: u64,
    missed: tokio::time::MissedTickBehavior,
) -> Ticker {
    // The anchor `tokio::time::interval` takes: its first deadline is the instant it is made.
    let next_due = tokio::time::Instant::now();
    let mut inner = tokio::time::interval(std::time::Duration::from_millis(period_ms.max(1)));
    inner.set_missed_tick_behavior(missed);
    Ticker { inner, stream: stream.into(), period_ms, first: true, deferred_ms: None, missed, next_due }
}

#[cfg(feature = "sim")]
impl Ticker {
    /// Defer the next tick to `ms` from now; the period resumes after it. A deferral is a
    /// decision, so the next recorded tick carries `ms` as its nominal wait — a trace shows
    /// `tick(30000ms)` where the loop chose to wait, not a period that never elapsed.
    pub fn reset_after_ms(&mut self, ms: u64) {
        self.inner.reset_after(std::time::Duration::from_millis(ms));
        self.deferred_ms = Some(ms);
        self.first = false;
        self.next_due = tokio::time::Instant::now() + std::time::Duration::from_millis(ms);
    }

    /// Wait for the next tick.
    ///
    /// `Record` really waits and writes down the nominal elapsed time (`0` for the first tick, one
    /// period after, or the deferral a `reset_after_ms` asked for). `Replay` does not wait: the
    /// recorded duration advances the simulated clocks and the task yields once. A tick whose
    /// period differs from the recording is a divergence.
    ///
    /// The ticker's own state (`first`, the deferral, the next deadline) moves only **after** the
    /// wait completes and checks in, so a tick cancelled by a `select!` sibling is asked again, not
    /// skipped (zero-gaps Z5).
    pub async fn tick(&mut self) {
        let nominal = match self.deferred_ms {
            Some(ms) => ms,
            None if self.first => 0,
            None => self.period_ms,
        };
        match installed::mode() {
            None => {
                self.inner.tick().await;
            }
            Some(mycelium_sim::Mode::Record) => {
                self.inner.tick().await;
                installed::timer_record("tick", &self.stream, nominal);
            }
            Some(mycelium_sim::Mode::Replay) => {
                if installed::clock_paused() {
                    // As `Interval::poll_tick`: a deadline already passed is taken at once (a sleep to it
                    // would round up a millisecond), and the next deadline is decided from the instant the
                    // tick was taken, before the arbiter's turn-taking.
                    let due = self.next_due;
                    if due > tokio::time::Instant::now() {
                        tokio::time::sleep_until(due).await;
                    }
                    let now = tokio::time::Instant::now();
                    wait_turn("tick", &self.stream, nominal).await;
                    self.next_due = next_deadline(self.missed, due, now, std::time::Duration::from_millis(self.period_ms.max(1)));
                } else {
                    replay_timer("tick", &self.stream, nominal).await;
                }
            }
        }
        self.deferred_ms = None;
        self.first = false;
    }
}

// The third form: a chain of fixed waits (#892).
//
// A loop that calls `sleep_ms(stream, step)` again after each wait completes counts its steps from
// *whenever the last one ended*. On the paused clock of a replay that is exactly `k·step` after the
// chain began; on a recording's wall it is `k·step` plus every step's overshoot and every delay
// before the next one began, which accumulate. Each recorded entry still says `sleep(step)`, so a
// replay cannot see the drift, and after enough steps the replay's chain is a whole step ahead of
// the recording's: the k-th step completes on the paused clock while the recording's next choice is
// another task's wait that is still up to one step away. The arbiter (§3.1.2) orders choices due at
// one instant; it cannot hold a wait for a whole step, and is not meant to. The tally heartbeat's
// 100 ms grace chain against the replay class's 2.5 s settle was the case (`faults/settle` recorded,
// `ae/tally-heartbeat-grace` replayed, at seq 66).
//
// A `SleepGrid` takes each step to a deadline on a grid anchored where the chain begins — `anchor +
// k·step`, as a `Burst` interval would — so a late step does not move the next one, the recording's
// k-th step ends within one step's lateness of `k·step` and not `k` steps' worth, and the replay,
// on the paused clock, ends it at `k·step` as well. Each step records `sleep(step)`, the entry the
// chained form wrote, so a trace reads the same.

/// A chain of fixed waits on a grid anchored at its creation, without the kernel.
#[cfg(not(feature = "sim"))]
pub struct SleepGrid {
    step: std::time::Duration,
    next_due: tokio::time::Instant,
}

/// A chain of `step_ms` waits whose k-th step ends `k·step_ms` after this call, however late the
/// steps before it ended. See the comment above [`SleepGrid`] for why a loop of [`sleep_ms`] is not
/// this.
#[cfg(not(feature = "sim"))]
#[inline]
pub fn sleep_grid_ms(_stream: impl Into<String>, step_ms: u64) -> SleepGrid {
    let step = std::time::Duration::from_millis(step_ms);
    SleepGrid { step, next_due: tokio::time::Instant::now() + step }
}

#[cfg(not(feature = "sim"))]
impl SleepGrid {
    /// Wait for the next step's deadline. Cancel-safe: a step cancelled by a `select!` sibling is
    /// waited for again, to the same deadline.
    #[inline]
    pub async fn step(&mut self) {
        tokio::time::sleep_until(self.next_due).await;
        self.next_due += self.step;
    }
}

/// A chain of fixed waits on a grid anchored at its creation, through the kernel.
#[cfg(feature = "sim")]
pub struct SleepGrid {
    stream: String,
    step_ms: u64,
    next_due: tokio::time::Instant,
}

/// A chain of `step_ms` waits whose k-th step ends `k·step_ms` after this call, through the kernel.
#[cfg(feature = "sim")]
pub fn sleep_grid_ms(stream: impl Into<String>, step_ms: u64) -> SleepGrid {
    SleepGrid { stream: stream.into(), step_ms, next_due: tokio::time::Instant::now() + std::time::Duration::from_millis(step_ms) }
}

#[cfg(feature = "sim")]
impl SleepGrid {
    /// Wait for the next step's deadline and record it as `sleep(step)`. `Record` waits on the wall
    /// to the grid's deadline; `Replay` under a paused clock waits to the same deadline on that clock
    /// (a deadline already passed is taken at once, as the [`Ticker`]'s is) and then takes its turn
    /// at the arbiter; an unpaused replay yields once, as [`sleep_ms`] does. The deadline moves only
    /// after the step checks in, so a step cancelled by a `select!` sibling is asked again.
    pub async fn step(&mut self) {
        match installed::mode() {
            None => tokio::time::sleep_until(self.next_due).await,
            Some(mycelium_sim::Mode::Record) => {
                tokio::time::sleep_until(self.next_due).await;
                installed::timer_record("sleep", &self.stream, self.step_ms);
            }
            Some(mycelium_sim::Mode::Replay) => {
                if installed::clock_paused() {
                    if self.next_due > tokio::time::Instant::now() {
                        tokio::time::sleep_until(self.next_due).await;
                    }
                    wait_turn("sleep", &self.stream, self.step_ms).await;
                } else {
                    replay_timer("sleep", &self.stream, self.step_ms).await;
                }
            }
        }
        self.next_due += std::time::Duration::from_millis(self.step_ms);
    }
}

// ── A wait a stop races (#913) ───────────────────────────────────────────────────────────────
//
// A loop that waits `select! { biased; stop, step }` decides "one more step, or stop" by which of the
// two is ready when it is polled — on a recording's wall. The decision was not recorded: a step that
// won was written down, a stop that won left nothing, and a replay on the paused clock ran the same
// race on a different timeline. The tally heartbeat's grace was the case (#913, #892's second
// symptom): a step recorded just before shutdown was dropped by the replay's stop (the trace not
// exhausted), or needed more paused time than the arbiter holds a choice for (a divergence at
// `shutdown-flush`), or met the sweep's strict reads (a divergence at once).
//
// So the stop is a recorded choice, and it is recorded **where it is asked**. The stopper calls
// [`stop_point`] with the loop's stream at the instant it asks, with no await between the two: the
// loop is suspended at its wait then (one thread per node), and its wait races the stop first, so no
// wait of the loop's is taken after that point and every one taken before it is already recorded.
// The point is a fact of the stopper's synchronous section, so it falls at one place in the trace.
// (It was first recorded by the loop, when next polled after the ask: that put it among whatever
// other tasks ran in the same scheduler hop, and a replay whose loop waited its turn behind another
// task's strict read diverged — the replay class of `mycelium test --faults`, a `swim/probe` tick's
// wall read.)
//
// `step_or_stop` and `tick_or_stop` race as before with no kernel and while recording. A replay does
// not race: it asks the trace what the loop's stream holds next. A wait is taken, whatever the stop
// says, because the recording took it. A recorded stop, or nothing (a recording cut off before the
// loop was stopped), means the loop takes no more waits: it calls `decided` and awaits its stop. A
// replay's stopper waits for that `decided` before its stop point, so the waits the recording took
// before the ask are consumed first; the wait records nothing, and in the usual case — the loop
// decided at its previous wait — it is ready at once and does not yield.

/// How a wait that a stop raced ended.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Waited {
    /// The wait elapsed: the loop takes its step.
    Elapsed,
    /// The stop won: the loop ends.
    Stopped,
}

/// Is this thread's kernel replaying? `false` with none installed, and in every build without `sim`.
#[cfg(not(feature = "sim"))]
#[inline]
pub fn is_replaying() -> bool {
    false
}

/// Is this thread's kernel replaying? `false` with none installed.
#[cfg(feature = "sim")]
pub fn is_replaying() -> bool {
    installed::mode() == Some(mycelium_sim::Mode::Replay)
}

/// The stopper's record that it stopped the loop on `stream` here — see the section comment above
/// [`Waited`]. Nothing without the kernel.
#[cfg(not(feature = "sim"))]
#[inline]
pub fn stop_point(_stream: &str) {}

/// The stopper's record that it stopped the loop on `stream` here, as `stop(0ms)` on that stream: written
/// while recording, checked strictly in a replay (the recorded next choice must be this stop). Call it at
/// the ask, with no await between the two, and in a replay only once the loop has decided.
#[cfg(feature = "sim")]
pub fn stop_point(stream: &str) {
    match installed::mode() {
        None => {}
        Some(mycelium_sim::Mode::Record) => installed::timer_record("stop", stream, 0),
        Some(mycelium_sim::Mode::Replay) => {
            let _ = installed::timer_replay("stop", stream, 0);
        }
    }
}

/// Did the recording take another wait on `stream`? Its next recorded choice there is a wait, not a stop
/// and not nothing.
#[cfg(feature = "sim")]
fn recorded_another_wait(stream: &str) -> bool {
    installed::next_own_timer(stream).is_some_and(|r| r != "stop(0ms)")
}

#[cfg(not(feature = "sim"))]
impl SleepGrid {
    /// The next step, unless `stop` is ready first — see the section comment above [`Waited`].
    pub async fn step_or_stop(&mut self, stop: impl std::future::Future<Output = ()>, decided: impl FnOnce()) -> Waited {
        let won = tokio::select! { biased;
            _ = stop => Waited::Stopped,
            _ = self.step() => Waited::Elapsed,
        };
        if won == Waited::Stopped {
            decided();
        }
        won
    }
}

#[cfg(feature = "sim")]
impl SleepGrid {
    /// The next step, unless `stop` is ready first; in a replay, the step if the recording took it — see the
    /// section comment above [`Waited`]. Cancel-safe as [`Self::step`] is.
    pub async fn step_or_stop(&mut self, stop: impl std::future::Future<Output = ()>, decided: impl FnOnce()) -> Waited {
        if installed::mode() == Some(mycelium_sim::Mode::Replay) {
            if recorded_another_wait(&self.stream) {
                self.step().await;
                return Waited::Elapsed;
            }
            decided();
            stop.await;
            return Waited::Stopped;
        }
        let won = tokio::select! { biased;
            _ = stop => Waited::Stopped,
            _ = self.step() => Waited::Elapsed,
        };
        if won == Waited::Stopped {
            decided();
        }
        won
    }
}

#[cfg(not(feature = "sim"))]
impl Ticker {
    /// The next tick, unless `stop` is ready first — see the section comment above [`Waited`].
    pub async fn tick_or_stop(&mut self, stop: impl std::future::Future<Output = ()>, decided: impl FnOnce()) -> Waited {
        let won = tokio::select! { biased;
            _ = stop => Waited::Stopped,
            _ = self.tick() => Waited::Elapsed,
        };
        if won == Waited::Stopped {
            decided();
        }
        won
    }
}

#[cfg(feature = "sim")]
impl Ticker {
    /// The next tick, unless `stop` is ready first; in a replay, the tick if the recording took it — see the
    /// section comment above [`Waited`]. Cancel-safe as [`Self::tick`] is.
    pub async fn tick_or_stop(&mut self, stop: impl std::future::Future<Output = ()>, decided: impl FnOnce()) -> Waited {
        if installed::mode() == Some(mycelium_sim::Mode::Replay) {
            if recorded_another_wait(&self.stream) {
                self.tick().await;
                return Waited::Elapsed;
            }
            decided();
            stop.await;
            return Waited::Stopped;
        }
        let won = tokio::select! { biased;
            _ = stop => Waited::Stopped,
            _ = self.tick() => Waited::Elapsed,
        };
        if won == Waited::Stopped {
            decided();
        }
        won
    }
}

// ── A bounded wait for something else (#833) ──────────────────────────────────────────────────
//
// "Wait for the work to end, at most 2 s" was written `select! { ended, sleep_ms(stream, left) }` in a loop that
// recomputed `left`. Three things went wrong with it under the kernel. A sleep is recorded only when it completes, so
// one the work's end cancelled left no entry, and an unpaused replay, which asks the trace on a sleep's first poll,
// diverged there. A paused replay ran the race again on its own clock. And `left` was a span of the real clock, so even a
// wait that ran out asked for another number of milliseconds than the recording had.
//
// So the bound is one wait with one length, however often its loop comes round, and which side won is read from the
// trace: a recorded wait on this stream means that the bound ran out, and nothing means that the other side came first.
// Several bounds of one site can be waited for at once, and a stream's next entry is the only thing that says whose it is, so
// each has a stream of its own: the site's name and the number of its creation in the run, `authority/cancel-confirm#2`.
//
// **The caller takes the answer as it is.** `None` is "ran out", and a loop that reads its state once more after it can find the
// work ended, in a replay too, where work takes no time: the replay then has another outcome than the recording, and says nothing.
//
// Three things a caller must know:
// - the number is the order of creation, so two bounds of one site made in the other order in a replay **take each other's outcomes**,
//   and nothing says so;
// - a replay that takes a bound's running out does not poll the other side meanwhile. So another `Deadline` inside that side, or a
//   recorded reading in it, diverges though nothing departed;
// - for the same reason a loop round a `Deadline` makes no recorded reading each time it comes round.

/// A bound on a wait for something else: `ms` from its creation. See the section comment above.
pub struct Deadline {
    due:    tokio::time::Instant,
    passed: bool,
    #[cfg(feature = "sim")]
    stream: String,
    #[cfg(feature = "sim")]
    ms:     u64,
}

/// A [`Deadline`] `ms` from now. `stream` names the site.
pub fn deadline_ms(stream: impl Into<String>, ms: u64) -> Deadline {
    #[cfg(not(feature = "sim"))]
    let _ = stream;
    Deadline {
        due: tokio::time::Instant::now() + std::time::Duration::from_millis(ms),
        passed: false,
        #[cfg(feature = "sim")]
        stream: installed::numbered(stream.into()),
        #[cfg(feature = "sim")]
        ms,
    }
}

/// How [`first_of`] ended.
#[derive(Debug, PartialEq, Eq)]
pub enum First<T> {
    /// The other side came first.
    Other(T),
    /// The bound at this place in the list ran out.
    Ran(usize),
}

impl Deadline {
    /// Wait for `other`: its value, or `None` when the bound runs out first. `other` is preferred when both are ready.
    /// Once it has run out it answers `None` at once. A `None` is the caller's answer: see the section comment above.
    pub async fn unless<T>(&mut self, other: impl std::future::Future<Output = T>) -> Option<T> {
        if self.passed { return None; }
        match first_of(&mut [self], other).await {
            First::Other(v) => Some(v),
            First::Ran(_) => None,
        }
    }

    /// Whichever of the two runs out first.
    pub fn sooner(self, other: Deadline) -> Deadline {
        if other.due < self.due { other } else { self }
    }
}

/// Wait for `other`, or for the first of several bounds, those that have run out already left out. With none left, for `other`.
pub async fn first_of<T>(bounds: &mut [&mut Deadline], other: impl std::future::Future<Output = T>) -> First<T> {
    #[cfg(feature = "sim")]
    if installed::mode() == Some(mycelium_sim::Mode::Replay) {
        // Not a race: the recording says who won it. A bound that ran out is taken at its place, whatever `other` does
        // meanwhile, because the loop around it came back to wait for the same bound.
        let recorded = bounds.iter().enumerate().filter(|(_, b)| !b.passed)
            .filter_map(|(i, b)| installed::own_timer_at(&b.stream).map(|at| (at, i))).min();
        let Some((_, i)) = recorded else {
            let left: Vec<(String, u64)> = bounds.iter().filter(|b| !b.passed).map(|b| (b.stream.clone(), b.ms)).collect();
            return First::Other(as_recorded(&left, other).await);
        };
        let b = &mut *bounds[i];
        if installed::clock_paused() {
            tokio::time::sleep_until(b.due).await;
            wait_turn("sleep", &b.stream, b.ms).await;
        } else {
            let _ = installed::timer_replay("sleep", &b.stream, b.ms);
            tokio::task::yield_now().await;
        }
        b.passed = true;
        return First::Ran(i);
    }
    let next = bounds.iter().enumerate().filter(|(_, b)| !b.passed).min_by_key(|(_, b)| b.due).map(|(i, b)| (i, b.due));
    let Some((i, due)) = next else { return First::Other(other.await) };
    tokio::select! { biased;
        v = other => First::Other(v),
        _ = tokio::time::sleep_until(due) => {
            bounds[i].passed = true;
            #[cfg(feature = "sim")]
            if installed::mode() == Some(mycelium_sim::Mode::Record) {
                installed::timer_record("sleep", &bounds[i].stream, bounds[i].ms);
            }
            First::Ran(i)
        }
    }
}

/// How long of the machine's own time a replay waits for work that the recording saw end, with no choice made meanwhile. Long: a
/// machine that is held for less must not make a sound replay diverge ([`TIMEOUT_TURN_MS`] has the same reason, on tokio's clock).
#[cfg(feature = "sim")]
const WORK_GIVE_UP: std::time::Duration = std::time::Duration::from_secs(60);

#[cfg(feature = "sim")]
thread_local! {
    /// [`WORK_GIVE_UP`], which a test of the giving up makes short.
    static GIVE_UP_AFTER: std::cell::Cell<std::time::Duration> = const { std::cell::Cell::new(WORK_GIVE_UP) };
}

/// The other side of `bounds`, which the recording says came first. Work that does not come, because the build departed or the
/// recording stops here, diverges by the first bound's name. The machine's time and a thread of its own, not a timer: a timer would
/// let a paused clock run ahead of work that another thread does.
#[cfg(feature = "sim")]
async fn as_recorded<T>(bounds: &[(String, u64)], other: impl std::future::Future<Output = T>) -> T {
    let Some((stream, ms)) = bounds.first() else { return other.await };
    for (stream, _) in bounds {
        let site = stream.rsplit_once('#').map_or(stream.as_str(), |(site, _)| site);
        if installed::next_own_timer(site).is_some() {
            panic!("replay diverged: the recording has waits on `{site}` with no number, so it is older than `{stream}`: record it again");
        }
    }
    let mut other = std::pin::pin!(other);
    loop {
        let at = installed::position();
        let (still_waiting, ended) = std::sync::mpsc::channel::<()>();
        let (give_up, given_up) = tokio::sync::oneshot::channel::<()>();
        let after = GIVE_UP_AFTER.with(|g| g.get());
        std::thread::spawn(move || {
            if ended.recv_timeout(after) == Err(std::sync::mpsc::RecvTimeoutError::Timeout) { let _ = give_up.send(()); }
        });
        tokio::select! { biased;
            v = &mut other => return v,
            _ = given_up => {}
        }
        drop(still_waiting);
        if installed::position() == at {
            panic!(
                "replay diverged: the recording has no sleep({ms}ms) on `{stream}`, so what it bounds ended first; here it has not, in {after:?} of \
                 the machine's time with no choice made. Another build, a recording that stops here, or a machine that was held for as long. \
                 Recorded next: {}",
                installed::next_line().unwrap_or_else(|| "nothing".into()),
            );
        }
    }
}

// ── Randomness ───────────────────────────────────────────────────────────────────────────────
//
// Five named streams, from the inventory §2.2: `nonce`, `shed`, `jitter`, `select`, `govern`.
// Named rather than one generator because two subsystems sharing a generator are coupled — adding
// a draw in gossip shifts every later value in consensus, and a scenario replay of changed code
// then diverges *everywhere* instead of at the change.
//
// Without `sim` these are the `fastrand` calls they replaced, so the distribution a shipped build
// draws from is untouched. Under `sim` the value comes from the kernel's stream, and the mapping
// from a `u64` draw is documented at each site — a seam may change *where* a number comes from, but
// it must not quietly change *what kind* of number it is.

/// A nonce-style draw: a `u64` at or above `lo`.
#[cfg(not(feature = "sim"))]
#[inline]
pub fn rng_u64_from(_stream: &str, lo: u64) -> u64 {
    fastrand::u64(lo..)
}

/// A nonce-style draw, from the kernel's named stream.
///
/// The mapping folds the draw into `lo..=u64::MAX`. It is very slightly biased when `lo > 0`, which
/// is irrelevant for a nonce — the property that matters is uniqueness, not uniformity — and is
/// stated rather than hidden, because a seam that silently changed a distribution would be a bug
/// that only ever showed up as a statistical one.
#[cfg(feature = "sim")]
#[inline]
pub fn rng_u64_from(stream: &str, lo: u64) -> u64 {
    let draw = installed::with_seams(|| fastrand::u64(lo..), |s| s.rng_u64(stream));
    if lo == 0 {
        draw
    } else {
        lo.saturating_add(draw % (u64::MAX - lo + 1))
    }
}

/// A roll in `[0, 1)`.
#[cfg(not(feature = "sim"))]
#[inline]
pub fn rng_f32(_stream: &str) -> f32 {
    fastrand::f32()
}

/// A roll in `[0, 1)`, from the kernel's named stream.
///
/// Twenty-four bits over `2^24`, so the result is **never** `1.0` — `fastrand::f32()` is in `[0,1)`
/// and a shedding test pins exactly that (`ops.rs`: a fill of `0.0` must always shed). A seam that
/// could return `1.0` would break a property the production code already relies on.
#[cfg(feature = "sim")]
#[inline]
pub fn rng_f32(stream: &str) -> f32 {
    let draw = installed::with_seams(|| u64::from(fastrand::u32(..)) << 32, |s| s.rng_u64(stream));
    ((draw >> 40) as f32) / ((1u64 << 24) as f32)
}

// ── External inputs ──────────────────────────────────────────────────────────────────────────
//
// `ChoiceKind::Input` is the kernel's class for *what the world answered*: a destination's reply, a
// probe's answer, an LLM's completion. In a recording the call is made and its answer written down;
// in a replay the call is **not made** and the recorded answer returned — the one seam whose effect
// is suppressed in replay, because the effect is someone else's (an external side effect re-executed
// by a replay is the defect adopter-surface X5 closes). First production use: `mycelium-effects`'
// reconciler, its apply and probe.

/// An external input, made for real: no kernel in this build.
#[cfg(not(feature = "sim"))]
#[inline]
pub fn input(_seam: &str, _request: &str, observed: impl FnOnce() -> String) -> String {
    observed()
}

/// An external input through the kernel: recorded when recording, **not made** when replaying.
///
/// `seam` names the door (`effects/apply`, `effects/probe`), `request` what was asked (so a replay
/// that asks something else is a divergence, not a silent substitution), and `observed` makes the
/// call and renders its answer. With no kernel installed the call is made, as every seam falls back.
#[cfg(feature = "sim")]
#[inline]
pub fn input(seam: &str, request: &str, observed: impl FnOnce() -> String) -> String {
    let observed = std::cell::Cell::new(Some(observed));
    installed::with_seams(
        || (observed.take().expect("the fallback runs once"))(),
        |s| s.input(seam, request, || (observed.take().expect("the recording runs once"))()),
    )
}

/// Bytes produced by an operation that draws its own randomness — a hedged ML-DSA or ECDSA signature: no kernel here.
///
/// The backend takes its randomness inside the call and offers no way to supply it, so the seam is around the **result**.
/// What a recording holds is the signature, which is public; never the randomness, and never a key.
#[cfg(all(feature = "tls", not(feature = "sim")))]
#[inline]
pub(crate) fn input_bytes(_seam: &str, _request: impl FnOnce() -> String, observed: impl FnOnce() -> Option<Vec<u8>>) -> Option<Vec<u8>> {
    observed()
}

/// Bytes through the kernel: recorded as hex (`-` for a failure) when recording, **not produced** when replaying. A
/// recorded answer that is not hex stops the replay, as any divergence does.
#[cfg(all(feature = "tls", feature = "sim"))]
pub(crate) fn input_bytes(seam: &str, request: impl FnOnce() -> String, observed: impl FnOnce() -> Option<Vec<u8>>) -> Option<Vec<u8>> {
    let answer = input(seam, &request(), || match observed() {
        Some(bytes) => bytes.iter().map(|b| format!("{b:02x}")).collect(),
        None => "-".to_string(),
    });
    if answer == "-" {
        return None;
    }
    let digits: Option<Vec<u8>> = answer.chars().map(|c| c.to_digit(16).map(|d| d as u8)).collect();
    match digits {
        Some(d) if d.len() % 2 == 0 => Some(d.chunks(2).map(|p| (p[0] << 4) | p[1]).collect()),
        _ => panic!("replay diverged at input {seam}: the recorded answer is not hex"),
    }
}

/// An index below `n` — the shape every "pick one" and every shuffle step uses.
#[cfg(not(feature = "sim"))]
#[inline]
pub fn rng_usize_below(_stream: &str, n: usize) -> usize {
    fastrand::usize(..n)
}

/// An index below `n`, from the kernel's named stream.
///
/// `n == 0` returns `0` rather than panicking as `fastrand::usize(..0)` would: a seam is not the
/// place to change whether a caller's bug is a panic, but it is also not the place to introduce a
/// new one. Callers here always pass a non-empty length.
#[cfg(feature = "sim")]
#[inline]
pub fn rng_usize_below(stream: &str, n: usize) -> usize {
    if n == 0 {
        return 0;
    }
    let draw = installed::with_seams(|| fastrand::usize(..n) as u64, |s| s.rng_u64(stream));
    (draw % n as u64) as usize
}

/// A `u64` below `n`.
#[cfg(not(feature = "sim"))]
#[inline]
pub fn rng_u64_below(_stream: &str, n: u64) -> u64 {
    fastrand::u64(0..n)
}

/// A `u64` below `n`, from the kernel's named stream.
#[cfg(feature = "sim")]
#[inline]
pub fn rng_u64_below(stream: &str, n: u64) -> u64 {
    if n == 0 {
        return 0;
    }
    installed::with_seams(|| fastrand::u64(0..n), |s| s.rng_u64(stream)) % n
}

/// Shuffle in place.
#[cfg(not(feature = "sim"))]
#[inline]
pub fn rng_shuffle<T>(_stream: &str, slice: &mut [T]) {
    fastrand::shuffle(slice);
}

/// Shuffle in place, from the kernel's named stream.
///
/// Fisher–Yates over kernel draws rather than `fastrand::shuffle`, because a shuffle has to be
/// *one draw per step* for a replay to check it: a single opaque call would record nothing the
/// kernel could compare, and a changed shuffle would replay as identical.
#[cfg(feature = "sim")]
pub fn rng_shuffle<T>(stream: &str, slice: &mut [T]) {
    if slice.len() < 2 {
        return;
    }
    for i in (1..slice.len()).rev() {
        let j = rng_usize_below(stream, i + 1);
        slice.swap(i, j);
    }
}

// ── Cryptographic randomness ─────────────────────────────────────────────────────────────────
//
// Key material and unguessable ids come from the operating system, in every build, `sim` included: a replayed run
// must never mint a key a recording could predict, so these are **not** replay seams and the kernel never supplies
// them. They live here so that every such draw goes through one named door. `scripts/check-sim-seams.sh` counts the
// door's callers (`os_random_fill`, `os_random_u64`, `generate_signing_key`) as well as any site that reaches the OS
// source directly (`OsRng`, `SysRng`, `getrandom::`): routing a draw through this door does not make it replayable,
// so each caller sits in the baseline in the open. A value that must replay (a stream id, say) is wrapped by its
// caller in [`input`], which records the drawn value and supplies it on replay.
// (ed25519-dalek 3 moved to rand_core 0.10, which has no `OsRng`; rust-ecosystem-watch W10.)

/// The operating system's random source failed. Nothing safe can stand in for it, so each caller refuses what it was
/// doing rather than falling back to a predictable generator.
#[cfg(feature = "tls")]
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct OsRandomUnavailable(pub String);

#[cfg(feature = "tls")]
impl std::fmt::Display for OsRandomUnavailable {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        write!(f, "the operating system's random source failed: {}", self.0)
    }
}

#[cfg(feature = "tls")]
impl std::error::Error for OsRandomUnavailable {}

/// Fill `dest` from the operating system's cryptographic random source.
#[cfg(feature = "tls")]
pub fn os_random_fill(dest: &mut [u8]) -> Result<(), OsRandomUnavailable> {
    getrandom::fill(dest).map_err(|e| OsRandomUnavailable(e.to_string()))
}

/// A `u64` from the operating system's cryptographic random source (a fleet tag, a temporary file's name).
#[cfg(feature = "tls")]
pub fn os_random_u64() -> Result<u64, OsRandomUnavailable> {
    let mut b = [0u8; 8];
    os_random_fill(&mut b)?;
    Ok(u64::from_le_bytes(b))
}

/// A fresh Ed25519 signing key: a 32-byte seed from [`os_random_fill`], as `SigningKey::generate` draws it. The seed
/// is wiped when this returns; the key wipes its own copy on drop.
#[cfg(feature = "tls")]
pub fn generate_signing_key() -> Result<ed25519_dalek::SigningKey, OsRandomUnavailable> {
    let mut seed = zeroize::Zeroizing::new([0u8; 32]);
    os_random_fill(&mut seed[..])?;
    Ok(ed25519_dalek::SigningKey::from_bytes(&seed))
}

// ── Channels ─────────────────────────────────────────────────────────────────────────────────
//
// "Was the queue full" is a decision, not an accident. A full gossip shard drops a frame; a full WAL
// channel skips an append; both change what the node then does. The inventory puts capacity and
// fullness in the kernel so fullness becomes a *schedulable fault* rather than something a test
// hopes to provoke by timing.
//
// The shape differs from storage, and it has to. A file write in replay can be skipped — the disk is
// restored from the bundle. A channel send **cannot**: its effect is in-process and the replay is
// reproducing that process. So the kernel decides the verdict, and the call site honours it — the
// send is performed when and only when the recording says it happened.

/// What the kernel decided about a bounded send.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum ChanVerdict {
    /// The message went into the channel.
    Sent,
    /// The channel was full. The message did not go in, and the caller takes its drop path.
    Full,
    /// The receiver is gone.
    Closed,
}

// Only the `sim` path encodes a verdict into a trace; in a shipped build these would be dead, and
// the --no-default-features clippy is the gate that says so.
#[cfg(feature = "sim")]
impl ChanVerdict {
    fn encode(self) -> String {
        match self {
            ChanVerdict::Sent => "Sent".into(),
            ChanVerdict::Full => "Full".into(),
            ChanVerdict::Closed => "Closed".into(),
        }
    }

    fn decode(s: &str) -> Self {
        match s {
            "Sent" => ChanVerdict::Sent,
            "Closed" => ChanVerdict::Closed,
            // An unreadable verdict is treated as `Full`: the conservative reading, because a
            // dropped frame is recoverable and a phantom send is not.
            _ => ChanVerdict::Full,
        }
    }
}

/// Send on a bounded channel, without the kernel.
#[cfg(not(feature = "sim"))]
#[inline]
pub fn chan_try_send<T>(
    stream: &str,
    tx: &tokio::sync::mpsc::Sender<T>,
    msg: T,
) -> ChanVerdict {
    chan_try_send_within(stream, tx, msg, true)
}

/// [`chan_try_send`] for a sender with a bound of its own beside the channel's: without `room` the channel is `Full` to it.
#[cfg(not(feature = "sim"))]
#[inline]
pub fn chan_try_send_within<T>(_stream: &str, tx: &tokio::sync::mpsc::Sender<T>, msg: T, room: bool) -> ChanVerdict {
    send_within(tx, msg, room)
}

fn send_within<T>(tx: &tokio::sync::mpsc::Sender<T>, msg: T, room: bool) -> ChanVerdict {
    // A closed channel says so, whoever asks.
    if !room && !tx.is_closed() {
        return ChanVerdict::Full;
    }
    verdict_of(tx.try_send(msg))
}

/// Send on a bounded channel, through the kernel.
///
/// In `Record` the real send decides and is written down. In `Replay` the recorded verdict decides:
/// `Sent` performs the send, anything else does not — and the message is dropped, exactly as the
/// recording dropped it. A replayed `Sent` that finds the channel full is a divergence: the replay's
/// channel state has departed from the recording's, and stopping is better than quietly losing a
/// frame the recording delivered.
#[cfg(feature = "sim")]
pub fn chan_try_send<T>(stream: &str, tx: &tokio::sync::mpsc::Sender<T>, msg: T) -> ChanVerdict {
    chan_try_send_within(stream, tx, msg, true)
}

/// [`chan_try_send`] for a sender with a bound of its own beside the channel's: without `room` the channel is `Full` to it. Whether
/// it had room is not the inputs' to say, so the verdict is recorded and replayed as any other send's.
#[cfg(feature = "sim")]
pub fn chan_try_send_within<T>(stream: &str, tx: &tokio::sync::mpsc::Sender<T>, msg: T, room: bool) -> ChanVerdict {
    match installed::chan_mode() {
        // No kernel: the real send, unchanged.
        None => send_within(tx, msg, room),
        Some(mycelium_sim::Mode::Record) => {
            let verdict = send_within(tx, msg, room);
            installed::chan_record(stream, &verdict.encode());
            verdict
        }
        Some(mycelium_sim::Mode::Replay) => {
            let recorded = ChanVerdict::decode(&installed::chan_replay(stream));
            if recorded == ChanVerdict::Sent {
                // The recording delivered it, so the replay must too — a channel's effect is
                // in-process, and the replay is reproducing that process.
                let actual = verdict_of(tx.try_send(msg));
                assert!(
                    actual == ChanVerdict::Sent,
                    "replay diverged at chan {stream}: the recording sent, the replay got \
                     {actual:?} — the replay's channel state has departed from the recording's"
                );
            }
            // Recorded `Full`/`Closed`: `msg` is dropped here, which is what the recording did.
            recorded
        }
    }
}

/// Take what is **already queued** on `rx`, one message at a time, for as long as `more` says to
/// go on — the WAL writer's group commit (identity-and-lifecycle §9 O11). `more` sees each message
/// after it is taken (a message cannot be put back) and answers whether to take another: `false` at
/// a message that ends the batch, or once the batch is at its cap. The drain stops, too, when the
/// queue is empty or closed.
///
/// How many messages were queued at that instant is a scheduling fact, not a function of the
/// inputs, and it decides how many records one `write_all` carries — so it is a recorded choice
/// (inventory §2, `wal/drain`). Without the kernel: the real drain.
///
/// `record_empty`: the caller's next step records nothing either way (the WAL writer's poisoned
/// arm refuses a batch without a file effect), so a drain that took nothing is recorded too — else
/// the replay of that drain reads the *next* recorded drain as its own (#824's review, M1).
#[cfg(not(feature = "sim"))]
pub async fn chan_drain<T>(
    _stream: &str,
    rx: &mut tokio::sync::mpsc::Receiver<T>,
    _record_empty: bool,
    more: impl FnMut(&T) -> bool,
) -> Vec<T> {
    drain_now(rx, more)
}

/// [`chan_drain`] through the kernel. In `Record` the real drain decides, and its count is written
/// down **only when it took something** (or when `record_empty` says the caller records nothing
/// after it), so a lone message records exactly what it recorded before group commit existed. In
/// `Replay` the recorded count decides: the drain awaits exactly that many
/// messages (they were sent by the same schedule, so they arrive), and a `more` that ends the batch
/// before the recorded count is a divergence — the replay's messages are not the recording's.
#[cfg(feature = "sim")]
pub async fn chan_drain<T>(
    stream: &str,
    rx: &mut tokio::sync::mpsc::Receiver<T>,
    record_empty: bool,
    mut more: impl FnMut(&T) -> bool,
) -> Vec<T> {
    match installed::chan_mode() {
        None => drain_now(rx, more),
        Some(mycelium_sim::Mode::Record) => {
            let taken = drain_now(rx, more);
            if !taken.is_empty() || record_empty {
                installed::drain_record(stream, taken.len());
            }
            taken
        }
        Some(mycelium_sim::Mode::Replay) => {
            after_a_timeout().await;
            let n = installed::drain_replay(stream);
            let mut taken = Vec::with_capacity(n);
            for i in 0..n {
                let Some(m) = rx.recv().await else {
                    panic!("replay diverged at chan {stream}/drain: the recording took {n}, the channel closed after {i}");
                };
                let go_on = more(&m);
                taken.push(m);
                assert!(
                    go_on || i + 1 == n,
                    "replay diverged at chan {stream}/drain: the recording took {n}, the batch ended at {}", i + 1
                );
            }
            taken
        }
    }
}

/// The drain itself: `try_recv` until the queue is empty or closed, or `more` says stop.
fn drain_now<T>(rx: &mut tokio::sync::mpsc::Receiver<T>, mut more: impl FnMut(&T) -> bool) -> Vec<T> {
    let mut taken = Vec::new();
    while let Ok(m) = rx.try_recv() {
        let go_on = more(&m);
        taken.push(m);
        if !go_on {
            break;
        }
    }
    taken
}

/// The verdict a `try_send` result carries.
#[inline]
fn verdict_of<T>(r: Result<(), tokio::sync::mpsc::error::TrySendError<T>>) -> ChanVerdict {
    use tokio::sync::mpsc::error::TrySendError;
    match r {
        Ok(())                       => ChanVerdict::Sent,
        Err(TrySendError::Full(_))   => ChanVerdict::Full,
        Err(TrySendError::Closed(_)) => ChanVerdict::Closed,
    }
}

// ── Storage ──────────────────────────────────────────────────────────────────────────────────
//
// These wrap the three effects the durability argument turns on: the write, the file sync, and the
// *directory* sync that makes a rename survive a power loss (v2.4.4). Their **order** is the
// property — "fsync the directory before truncating the WAL" is a sequence, and a trace catches its
// removal even before the storage model of PR 4 can simulate the loss it prevents.
//
// What this does *not* yet do: model storage state. A replay checks the sequence and content of
// effects; it does not reconstruct the disk, so it cannot yet answer "what would a reader see after
// a power loss". That needs the three-layer model (process memory · page cache · durable ·
// directory metadata) and the fault injection in PR 4. Said here rather than left to be assumed.

/// `write_all` **followed by `flush`**, recorded as one effect.
///
/// The flush is load-bearing, not tidiness. `tokio::fs::File::write_all` copies into an in-process
/// buffer and queues the real syscall on a blocking thread, returning `Ok` **before it runs**. Worse,
/// `File::sync_data` completes that in-flight write and then *discards* its error (it is stashed in
/// the file's `last_write_err` and surfaces on the **next** write), so a `write_all` + `sync_data`
/// pair returns `Ok` for a record that failed with `ENOSPC` — and the durability receipt built on
/// that pair claimed `OnDisk` for bytes that never reached the disk.
///
/// Flushing here makes the error surface against **the record that caused it**, which is what a
/// receipt naming a rung requires. `do_snapshot` already flushed for the same reason before reading
/// the tail back; the receipt path did not.
#[cfg(not(feature = "sim"))]
#[inline]
pub async fn fs_write_all(
    file: &mut tokio::fs::File,
    _name: &str,
    bytes: &[u8],
) -> std::io::Result<()> {
    use tokio::io::AsyncWriteExt as _;
    file.write_all(bytes).await?;
    file.flush().await
}

/// `write_all`, through the kernel.
#[cfg(feature = "sim")]
pub async fn fs_write_all(
    file: &mut tokio::fs::File,
    name: &str,
    bytes: &[u8],
) -> std::io::Result<()> {
    use tokio::io::AsyncWriteExt as _;
    // The effect happens in both modes (see `installed::kernel_fs`); the kernel decides the outcome,
    // so a recorded failure replays as a failure.
    // Decide first, then act — see `installed::planned_fs`. In replay a recorded failure means the
    // effect does not happen at all, which is what makes a fault sweep honest.
    after_a_timeout().await;
    if let Some(decided) = installed::planned_fs(name, "write_all", bytes, false) {
        return match decided {
            Ok(()) => {
                let res = async {
                    file.write_all(bytes).await?;
                    file.flush().await
                }
                .await;
                assert!(
                    res.is_ok(),
                    "replay diverged at {name}/write_all: the recording succeeded, the replay got {res:?}"
                );
                Ok(())
            }
            Err(e) => Err(std::io::Error::other(e)),
        };
    }
    // One effect = a *completed* write. See the non-`sim` arm for why the flush is load-bearing.
    let res = async {
        file.write_all(bytes).await?;
        file.flush().await
    }
    .await;
    let verdict = installed::kernel_fs(
        name,
        "write_all",
        bytes,
        false,
        res.is_ok(),
        &res.as_ref().err().map(|e| e.to_string()).unwrap_or_default(),
    );
    settle(res, verdict)
}

/// A whole-file write.
#[cfg(not(feature = "sim"))]
#[inline]
pub async fn fs_write(
    path: &std::path::Path,
    _name: &str,
    bytes: &[u8],
) -> std::io::Result<()> {
    tokio::fs::write(path, bytes).await
}

/// A whole-file write, through the kernel.
#[cfg(feature = "sim")]
pub async fn fs_write(
    path: &std::path::Path,
    name: &str,
    bytes: &[u8],
) -> std::io::Result<()> {
    // Decide first, then act — see `installed::planned_fs`. In replay a recorded failure means the
    // effect does not happen at all, which is what makes a fault sweep honest.
    after_a_timeout().await;
    if let Some(decided) = installed::planned_fs(name, "write", bytes, false) {
        return match decided {
            Ok(()) => {
                let res = tokio::fs::write(path, bytes).await;
                assert!(
                    res.is_ok(),
                    "replay diverged at {name}/write: the recording succeeded, the replay got {res:?}"
                );
                Ok(())
            }
            Err(e) => Err(std::io::Error::other(e)),
        };
    }
    let res = tokio::fs::write(path, bytes).await;
    let verdict = installed::kernel_fs(
        name,
        "write",
        bytes,
        false,
        res.is_ok(),
        &res.as_ref().err().map(|e| e.to_string()).unwrap_or_default(),
    );
    settle(res, verdict)
}

/// A rename — the step that publishes a snapshot, and whose durability needs the *directory* sync.
#[cfg(not(feature = "sim"))]
#[inline]
pub async fn fs_rename(
    from: &std::path::Path,
    to: &std::path::Path,
    _name: &str,
) -> std::io::Result<()> {
    tokio::fs::rename(from, to).await
}

/// A rename, through the kernel. The request carries both paths, because renaming *somewhere else*
/// is a different effect and a trace that recorded only the source would accept it.
#[cfg(feature = "sim")]
pub async fn fs_rename(
    from: &std::path::Path,
    to: &std::path::Path,
    name: &str,
) -> std::io::Result<()> {
    // **File names, not absolute paths.** Both ends are recorded because a rename that moved a
    // different file is a different effect — but an absolute path is run-specific (a temp directory
    // per run), and a request carrying one can only ever replay in the directory that produced it.
    // A bundle is meant to replay on another machine, so the request has to be portable.
    let name_of = |p: &std::path::Path| {
        p.file_name().map(|n| n.to_string_lossy().into_owned()).unwrap_or_default()
    };
    let both = format!("{}->{}", name_of(from), name_of(to));
    // Decide first, then act — see `installed::planned_fs`. In replay a recorded failure means the
    // effect does not happen at all, which is what makes a fault sweep honest.
    after_a_timeout().await;
    if let Some(decided) = installed::planned_fs(name, "rename", both.as_bytes(), false) {
        return match decided {
            Ok(()) => {
                let res = tokio::fs::rename(from, to).await;
                assert!(
                    res.is_ok(),
                    "replay diverged at {name}/rename: the recording succeeded, the replay got {res:?}"
                );
                Ok(())
            }
            Err(e) => Err(std::io::Error::other(e)),
        };
    }
    let res = tokio::fs::rename(from, to).await;
    let verdict = installed::kernel_fs(
        name,
        "rename",
        both.as_bytes(),
        false,
        res.is_ok(),
        &res.as_ref().err().map(|e| e.to_string()).unwrap_or_default(),
    );
    settle(res, verdict)
}

/// Read a whole file.
#[cfg(not(feature = "sim"))]
#[inline]
pub async fn fs_read(path: &std::path::Path, _name: &str) -> std::io::Result<Vec<u8>> {
    tokio::fs::read(path).await
}

/// Read a whole file, **checked** against the recording rather than supplied by it.
///
/// # Why a read is checked and a write is supplied
///
/// A write's bytes are its *request* — the kernel already knows them, so a replay can skip the
/// effect entirely. A read's bytes are its *result*, and the trace is a line per decision: putting
/// a snapshot's contents in it would make the trace the disk image. The bundle already carries disk
/// images (`initial/`), so in replay the read really happens, against the restored state, and the
/// seam compares what came back with what was recorded.
///
/// That makes this a **divergence check on recovery**: *the recovery read returned different bytes
/// than the recording did* is exactly the v2.4.3 class of failure — where a read error was mapped
/// to an empty tail and acknowledged records were truncated away. A harness that supplied the
/// recorded bytes instead would have replayed straight past it.
#[cfg(feature = "sim")]
pub async fn fs_read(path: &std::path::Path, name: &str) -> std::io::Result<Vec<u8>> {
    after_a_timeout().await;
    let res = tokio::fs::read(path).await;
    // The result, canonically: what came back, not how long it was. Two snapshots of equal length
    // are different snapshots.
    let digest: Vec<u8> = match &res {
        Ok(bytes) => bytes.clone(),
        Err(_) => Vec::new(),
    };
    // The kernel decides the outcome the caller sees. A read is still *performed* — its bytes are
    // its result, not its request, so there is nothing to supply — but a recorded failure has to
    // come back as a failure, or a fault injected at a read is silently ignored. That matters here
    // more than anywhere: v2.4.3 exists because a failed WAL-tail read was treated as an empty tail
    // and the records it could not see were truncated away.
    match installed::kernel_fs(
        name,
        "read",
        &digest,
        false,
        res.is_ok(),
        &res.as_ref().err().map(|e| e.to_string()).unwrap_or_default(),
    ) {
        Ok(()) => res,
        // The kernel's verdict, on the real error when there is one (its kind survives: a tail read's
        // `NotFound` is an empty tail, not a refusal).
        Err(e) => Err(res.err().unwrap_or_else(|| std::io::Error::other(e))),
    }
}

/// The outcome a caller sees after an effect was performed and reported: the kernel's verdict,
/// carried on the real error when there is one so its kind survives, and on a stand-in otherwise
/// (a recorded failure replayed over a disk that succeeded).
#[cfg(feature = "sim")]
fn settle(res: std::io::Result<()>, verdict: Result<(), String>) -> std::io::Result<()> {
    match verdict {
        Ok(()) => Ok(()),
        Err(e) => Err(res.err().unwrap_or_else(|| std::io::Error::other(e))),
    }
}

/// One storage effect of code that blocks (a companion's log, called off the runtime): `effect` performs it, `name` is the
/// file's stream and `request` what is asked of it, as the async functions here record them.
#[cfg(not(feature = "sim"))]
#[inline]
pub fn fs_blocking(_name: &str, _op: &str, _request: &[u8], _sync: bool, effect: impl FnOnce() -> std::io::Result<()>) -> std::io::Result<()> {
    effect()
}

/// One blocking storage effect, through the kernel: a recorded failure is an effect that does not happen in a replay.
#[cfg(feature = "sim")]
pub fn fs_blocking(name: &str, op: &str, request: &[u8], sync: bool, effect: impl FnOnce() -> std::io::Result<()>) -> std::io::Result<()> {
    if let Some(decided) = installed::planned_fs(name, op, request, sync) {
        return match decided {
            Ok(()) => {
                let res = effect();
                assert!(res.is_ok(), "replay diverged at {name}/{op}: the recording succeeded, the replay got {res:?}");
                Ok(())
            }
            Err(e) => Err(std::io::Error::other(e)),
        };
    }
    let res = effect();
    let verdict = installed::kernel_fs(name, op, request, sync, res.is_ok(), &res.as_ref().err().map(|e| e.to_string()).unwrap_or_default());
    settle(res, verdict)
}

/// `sync_data` on a file.
#[cfg(not(feature = "sim"))]
#[inline]
pub async fn fs_sync_data(file: &tokio::fs::File, _name: &str) -> std::io::Result<()> {
    file.sync_data().await
}

/// `sync_data`, through the kernel. The empty byte slice is deliberate: a sync has no content, and
/// what makes it a distinct effect is the file it names and the flag.
#[cfg(feature = "sim")]
pub async fn fs_sync_data(file: &tokio::fs::File, name: &str) -> std::io::Result<()> {
    // Decide first, then act — see `installed::planned_fs`. In replay a recorded failure means the
    // effect does not happen at all, which is what makes a fault sweep honest.
    after_a_timeout().await;
    if let Some(decided) = installed::planned_fs(name, "sync_data", &[], true) {
        return match decided {
            Ok(()) => {
                let res = file.sync_data().await;
                assert!(
                    res.is_ok(),
                    "replay diverged at {name}/sync_data: the recording succeeded, the replay got {res:?}"
                );
                Ok(())
            }
            Err(e) => Err(std::io::Error::other(e)),
        };
    }
    let res = file.sync_data().await;
    let verdict = installed::kernel_fs(
        name,
        "sync_data",
        &[],
        true,
        res.is_ok(),
        &res.as_ref().err().map(|e| e.to_string()).unwrap_or_default(),
    );
    settle(res, verdict)
}

/// `sync_all` on a directory — what makes a preceding `rename` survive a power loss.
#[cfg(not(feature = "sim"))]
#[inline]
pub async fn fs_sync_dir(dir: &tokio::fs::File, _name: &str) -> std::io::Result<()> {
    dir.sync_all().await
}

/// The directory sync, through the kernel. Recorded under its own op so the *ordering* property —
/// directory sync before WAL truncation — is visible in the trace and a divergence when removed.
#[cfg(feature = "sim")]
pub async fn fs_sync_dir(dir: &tokio::fs::File, name: &str) -> std::io::Result<()> {
    // Decide first, then act — see `installed::planned_fs`. In replay a recorded failure means the
    // effect does not happen at all, which is what makes a fault sweep honest.
    after_a_timeout().await;
    if let Some(decided) = installed::planned_fs(name, "sync_dir", &[], true) {
        return match decided {
            Ok(()) => {
                let res = dir.sync_all().await;
                assert!(
                    res.is_ok(),
                    "replay diverged at {name}/sync_dir: the recording succeeded, the replay got {res:?}"
                );
                Ok(())
            }
            Err(e) => Err(std::io::Error::other(e)),
        };
    }
    let res = dir.sync_all().await;
    let verdict = installed::kernel_fs(
        name,
        "sync_dir",
        &[],
        true,
        res.is_ok(),
        &res.as_ref().err().map(|e| e.to_string()).unwrap_or_default(),
    );
    settle(res, verdict)
}

#[cfg(all(test, feature = "sim"))]
mod tests {
    use super::*;
    use mycelium_sim::{Kernel, Sources};

    fn install_recording() {
        installed::install(SimContext {
            kernel:  Kernel::recording(),
            sources: Sources::seeded(9, 1_789_000_000_000),
            node:    "n1".into(),
            offsets: Default::default(),
        });
    }

    /// Two tasks whose waits differ, spawned longest-first so spawn order and completion order
    /// disagree. The trace records a wait when it *completes*, so the recording's order is the
    /// short wait then the long one.
    async fn two_waits() {
        let slow = tokio::spawn(async { sleep_ms("slow", 50).await });
        let fast = tokio::spawn(async { sleep_ms("fast", 10).await });
        for h in [slow, fast] {
            if let Err(e) = h.await {
                std::panic::resume_unwind(e.into_panic());
            }
        }
    }

    /// Two tickers of one period whose first ticks fall due at the same paused instant — the
    /// membership and health loops at `health_check_interval_secs = 1`. `names` is the spawn order;
    /// the returned vector is the completion order the ticks checked in.
    async fn two_tickers(names: [&'static str; 2]) -> Vec<&'static str> {
        let order: std::sync::Arc<std::sync::Mutex<Vec<&'static str>>> = std::sync::Arc::new(std::sync::Mutex::new(Vec::new()));
        let mut handles = Vec::new();
        for name in names {
            let o = std::sync::Arc::clone(&order);
            handles.push(tokio::spawn(async move {
                let mut t = interval_ms(name, 100, tokio::time::MissedTickBehavior::Skip);
                for _ in 0..3 {
                    t.tick().await;
                    o.lock().unwrap().push(name);
                }
            }));
        }
        for h in handles {
            if let Err(e) = h.await {
                std::panic::resume_unwind(e.into_panic());
            }
        }
        order.lock().unwrap().clone()
    }

    /// **The scheduler seam's second arm** (zero-gaps Z5, D5): two tasks due at the same paused
    /// instant wake in the *recorded* order, whichever tokio would have run first. The recording
    /// spawned `a` then `b`; the replay spawns `b` then `a`, and every tick still checks in as
    /// recorded, because a tick that is not the next recorded choice waits its turn instead of
    /// diverging. Written before the arbiter existed and seen diverging at the first tick.
    #[tokio::test]
    async fn two_equal_period_tickers_replay_in_the_recorded_order_whichever_wakes_first() {
        install_recording();
        let recorded = two_tickers(["tick/a", "tick/b"]).await;
        let trace = installed::take().expect("installed").kernel.trace().clone();
        assert_eq!(trace.len(), 6, "six ticks recorded: {}", trace.len());

        install_replaying_trace(trace);
        pause_clock_for_replay();
        let replayed = two_tickers(["tick/b", "tick/a"]).await;
        let ctx = installed::take().expect("installed");
        assert!(ctx.kernel.is_exhausted(), "every recorded tick was consumed");
        assert_eq!(replayed, recorded, "the replay checks in in the recorded order, not the spawn order");
    }

    /// A chain of 25 steps of 100 ms against one 2.5 s wait begun at the same instant — the tally heartbeat's grace
    /// chain against the replay class's settle (#892). `hold_ms` blocks the thread after each step, as a loaded
    /// runner's lateness does, in both runs; it moves the recording's wall and not the replay's paused clock.
    /// `grid` takes the steps on a [`SleepGrid`]; without it, each step is a fresh [`sleep_ms`], the form the
    /// heartbeat had.
    async fn chain_against_one_wait(grid: bool, hold_ms: u64) {
        let one = tokio::spawn(async { sleep_ms("one", 2_500).await });
        let chain = tokio::spawn(async move {
            let mut g = sleep_grid_ms("chain", 100);
            for _ in 0..25 {
                if grid {
                    g.step().await;
                } else {
                    sleep_ms("chain", 100).await;
                }
                std::thread::sleep(std::time::Duration::from_millis(hold_ms));
            }
        });
        for h in [one, chain] {
            if let Err(e) = h.await {
                std::panic::resume_unwind(e.into_panic());
            }
        }
    }

    /// **#892: a chain of fixed waits replays as it was recorded however late its steps ran.** Each step held
    /// 10 ms: a chain that counted from each step's end would reach its 23rd step only after the long wait in the
    /// recording, 200 ms before it on the replay's paused clock — the sibling below. On a grid the 25th step and
    /// the long wait fall due at one paused instant, and the arbiter orders them as the recording did, whichever
    /// that was. Written against the chained form first, and seen diverging.
    #[tokio::test(flavor = "current_thread")]
    async fn a_chain_of_waits_on_a_grid_replays_whatever_its_recording_lost_to_lateness() {
        install_recording();
        chain_against_one_wait(true, 10).await;
        let trace = installed::take().expect("installed").kernel.trace().clone();
        assert_eq!(trace.len(), 26, "25 steps and the one wait: {}", trace.len());

        install_replaying_trace(trace);
        pause_clock_for_replay();
        chain_against_one_wait(true, 10).await;
        let ctx = installed::take().expect("installed");
        assert!(ctx.kernel.is_exhausted(), "every recorded choice was consumed");
    }

    /// The plant for the test above: the same chain as one `sleep_ms` after another, the form the tally heartbeat's
    /// grace had. The recording's steps drift 10 ms each against the long wait, the replay's do not, and the replay
    /// takes a step the recording had not reached when the long wait ended.
    #[tokio::test(flavor = "current_thread")]
    #[should_panic(expected = "replay diverged")]
    async fn a_chain_of_waits_counted_from_each_end_diverges_once_lateness_adds_up_to_a_step() {
        install_recording();
        chain_against_one_wait(false, 10).await;
        let trace = installed::take().expect("installed").kernel.trace().clone();

        install_replaying_trace(trace);
        pause_clock_for_replay();
        chain_against_one_wait(false, 10).await;
    }

    /// Which side of #913 a run takes.
    #[derive(Clone, Copy, PartialEq, Eq, Debug)]
    enum StopForm {
        /// Before #913: the loop races `select! { biased; stop, wait }`, and the stopper signals after its first
        /// recorded choice — the tally heartbeat and `shutdown_with_timeout` as they were.
        Raced,
        /// #913: the stopper asks, and records its [`stop_point`] there, before its first recorded choice and with
        /// no await; only a replay's stopper waits, for the loop to decide, before the point.
        Recorded,
        /// The scoping plan's first form, refused in review: as `Recorded`, but the stopper waits in every mode,
        /// between its ask and its stop point.
        /// An await in the stopper's synchronous section is a scheduler hop in which a recording's other overdue
        /// tasks record first. Under load the runtime's driver runs in that hop; an unrecorded 1 ms sleep before
        /// the answer stands for it, so it runs every time.
        WaitedEverywhere,
    }

    /// The stopper's first recorded choice after its stop.
    #[derive(Clone, Copy, PartialEq, Eq, Debug)]
    enum First {
        /// None: the shutdown that had no frames to flush.
        Nothing,
        /// A seamed wait the arbiter holds — `shutdown-flush`.
        Flush,
        /// A strict read the arbiter does not hold — the sweep's wall reads and channel sends.
        WallRead,
    }

    /// The loop's period in [`a_loop_and_its_stopper`]: its waits fall due at 300, 600 and 900 ms.
    const LOOP_MS: u64 = 300;
    /// The stopper's seamed wait, just after the loop's second.
    const ONE_MS: u64 = 610;
    /// The recording's thread hold after it, to 940 ms on the wall: past the loop's third deadline.
    const HOLD_MS: u64 = 330;
    /// A third task's seamed wait, due in the recording while the thread is held.
    const OTHER_MS: u64 = 700;

    /// **#913's race, made deterministic.** A loop of [`LOOP_MS`] waits (a [`SleepGrid`], or a `Skip` [`Ticker`])
    /// and a stopper. The stopper's seamed [`ONE_MS`] wait is followed, in the recording only, by a [`HOLD_MS`]
    /// thread hold — a loaded runner; it moves the recording's wall past the loop's 900 ms deadline and leaves the
    /// replay's paused clock at 610 ms. With `poll_before_ask` an unrecorded 5 ms wait follows (the y2 driver's
    /// 25 ms poll), in which the recording's loop takes its overdue third wait and records it; the replay's stopper
    /// is then at 615 ms, 285 ms before that wait falls due on the paused clock — more than the arbiter holds a
    /// choice (4,096 rounds with a 1 ms paused sleep every 64: about 64 sleeps, which measured over 83 ms of paused
    /// time here). Then the stop, and the stopper's first recorded choice. `other` adds a seamed [`OTHER_MS`] wait
    /// in a third task.
    ///
    /// **The recording reaches its case every run** (#913's review: two plants missed it under load). A loaded
    /// runner can wake the stopper's [`ONE_MS`] wait in the same turn as the loop's wait 10 ms before it, and the
    /// hold then runs before the loop took that wait; with `Skip` the loop's next deadline moves past the hold and
    /// no tie is left. So the recording's stopper waits, unrecorded, until the loop has taken every wait due by
    /// [`ONE_MS`], and, where the case needs it, until the loop has taken its overdue wait in the poll or the other
    /// task has recorded its wait in the hop. Each wait stands for what the runner does in that turn, and only the
    /// recording takes it; [`record_and_replay_a_loop_and_its_stopper`] checks the trace for the case.
    async fn a_loop_and_its_stopper(ticker: bool, form: StopForm, first: First, poll_before_ask: bool, other: bool) {
        use std::sync::atomic::{AtomicBool, AtomicUsize, Ordering};
        /// The recording's turn until `reached`: unrecorded 1 ms waits, which only the recording takes.
        async fn until(reached: impl Fn() -> bool) {
            while !reached() {
                tokio::time::sleep(std::time::Duration::from_millis(1)).await;
            }
        }
        let replaying = is_replaying();
        let waits = std::sync::Arc::new(AtomicUsize::new(0));
        let other_done = std::sync::Arc::new(AtomicBool::new(false));
        let (stop_tx, stop_rx) = tokio::sync::watch::channel(false);
        let (decided_tx, mut decided_rx) = tokio::sync::watch::channel(false);
        let loop_waits = waits.clone();
        let the_loop = tokio::spawn(async move {
            let mut grid = sleep_grid_ms("loop", LOOP_MS);
            let mut tick = interval_ms("loop", LOOP_MS, tokio::time::MissedTickBehavior::Skip);
            for _ in 0..10 {
                let mut rx = stop_rx.clone();
                let stop = async move { let _ = rx.wait_for(|v| *v).await; };
                let decided = || { decided_tx.send_replace(true); };
                let waited = match form {
                    StopForm::Raced => tokio::select! { biased;
                        _ = stop => Waited::Stopped,
                        _ = async { if ticker { tick.tick().await } else { grid.step().await } } => Waited::Elapsed,
                    },
                    _ if ticker => tick.tick_or_stop(stop, decided).await,
                    _ => grid.step_or_stop(stop, decided).await,
                };
                if waited == Waited::Stopped {
                    break;
                }
                loop_waits.fetch_add(1, Ordering::SeqCst);
            }
            // The loop's exit answers too, as the heartbeat's drop guard does.
            decided_tx.send_replace(true);
        });
        let other_recorded = other_done.clone();
        let other = other.then(|| tokio::spawn(async move {
            sleep_ms("other", OTHER_MS).await;
            other_recorded.store(true, Ordering::SeqCst);
        }));
        sleep_ms("one", ONE_MS).await;
        let due = loop_waits_due_by(ticker, ONE_MS);
        if !replaying {
            until(|| waits.load(Ordering::SeqCst) >= due).await;
            std::thread::sleep(std::time::Duration::from_millis(HOLD_MS));
        }
        if poll_before_ask {
            tokio::time::sleep(std::time::Duration::from_millis(5)).await;
            if !replaying {
                until(|| waits.load(Ordering::SeqCst) > due).await;
            }
        }
        let first_choice = || async move {
            match first {
                First::Nothing => {}
                First::Flush => sleep_ms("flush", 2).await,
                First::WallRead => { let _ = wall_now_ms(); }
            }
        };
        match form {
            StopForm::Raced => {
                first_choice().await;
                stop_tx.send_replace(true);
            }
            StopForm::Recorded => {
                if replaying {
                    let _ = decided_rx.wait_for(|d| *d).await;
                }
                stop_point("loop");
                stop_tx.send_replace(true);
                first_choice().await;
            }
            StopForm::WaitedEverywhere => {
                stop_tx.send_replace(true);
                tokio::time::sleep(std::time::Duration::from_millis(1)).await;
                if !replaying && other.is_some() {
                    until(|| other_done.load(Ordering::SeqCst)).await;
                }
                let _ = decided_rx.wait_for(|d| *d).await;
                stop_point("loop");
                first_choice().await;
            }
        }
        for h in std::iter::once(the_loop).chain(other) {
            if let Err(e) = h.await {
                std::panic::resume_unwind(e.into_panic());
            }
        }
    }

    /// How many of the loop's waits fall due by `ms`: a grid's first is one period in, a ticker's is immediate.
    fn loop_waits_due_by(ticker: bool, ms: u64) -> usize {
        (ms / LOOP_MS) as usize + usize::from(ticker)
    }

    /// Record [`a_loop_and_its_stopper`], check the recording reached its case, replay it on the paused clock, and
    /// require the whole trace consumed. The case: with `poll_before_ask` the loop took the wait that ties with the
    /// stop (one more than were due by [`ONE_MS`]); with `WaitedEverywhere` and `other`, the other task's wait sits
    /// before the stop point. A plant that missed its case would pass for the wrong reason, or fail to fail.
    async fn record_and_replay_a_loop_and_its_stopper(ticker: bool, form: StopForm, first: First, poll_before_ask: bool, other: bool) {
        install_recording();
        a_loop_and_its_stopper(ticker, form, first, poll_before_ask, other).await;
        let trace = installed::take().expect("installed").kernel.trace().clone();
        let text = trace.to_text();
        let lines: Vec<&str> = text.lines().collect();
        let at = |stream: &str, op: &str| lines.iter().position(|l| l.contains(&format!("\t{stream}\t{op}(")));
        if poll_before_ask {
            let loop_waits = lines.iter().filter(|l| l.contains("\tloop\t") && !l.contains("\tstop(")).count();
            assert_eq!(loop_waits, loop_waits_due_by(ticker, ONE_MS) + 1, "the recording's loop took the wait that ties with the stop:\n{text}");
        }
        if form == StopForm::WaitedEverywhere && other {
            let (other_at, stop_at) = (at("other", "sleep"), at("loop", "stop"));
            assert!(other_at.is_some() && other_at < stop_at, "the other task's wait was recorded inside the stopper's section:\n{text}");
        }
        install_replaying_trace(trace.clone());
        pause_clock_for_replay();
        a_loop_and_its_stopper(ticker, form, first, poll_before_ask, other).await;
        let ctx = installed::take().expect("installed");
        resume_clock_after_replay();
        assert!(ctx.kernel.is_exhausted(), "the replay stopped at {} of {} recorded choices:\n{}", ctx.kernel.position(), trace.len(), trace.to_text());
    }

    /// **#913: a wait and a stop that tie replay as recorded.** The recording's loop took its third wait in the
    /// stopper's unrecorded poll, the replay's would reach it 285 ms after the stop — every first choice the
    /// stopper can have, on a grid and on a ticker. The trace says the loop waited and was then stopped; the
    /// replay takes the wait whatever the stop says, and the replay's stopper waits for the loop to decide before
    /// its stop point. Each `Raced` sibling below is the same run before #913, and fails.
    #[tokio::test(flavor = "current_thread")]
    async fn a_wait_and_a_stop_that_tie_replay_as_recorded() {
        for ticker in [false, true] {
            for first in [First::Nothing, First::Flush, First::WallRead] {
                record_and_replay_a_loop_and_its_stopper(ticker, StopForm::Recorded, first, true, false).await;
            }
        }
    }

    /// Before #913, the stopper's flush first (F2): its seamed 2 ms wait is the replay's next request, the
    /// recording's next choice is the loop's wait 283 ms away on the paused clock, and the arbiter gives up.
    #[tokio::test(flavor = "current_thread")]
    #[should_panic(expected = "replay diverged")]
    async fn before_913_a_raced_grid_step_stalls_the_stoppers_flush() {
        record_and_replay_a_loop_and_its_stopper(false, StopForm::Raced, First::Flush, true, false).await;
    }

    /// The same, on a ticker.
    #[tokio::test(flavor = "current_thread")]
    #[should_panic(expected = "replay diverged")]
    async fn before_913_a_raced_tick_stalls_the_stoppers_flush() {
        record_and_replay_a_loop_and_its_stopper(true, StopForm::Raced, First::Flush, true, false).await;
    }

    /// Before #913, nothing recorded after the stop (F1): the replay's stop wins the race the recording's wait
    /// won, and the recorded wait is never consumed.
    #[tokio::test(flavor = "current_thread")]
    #[should_panic(expected = "the replay stopped at")]
    async fn before_913_a_raced_grid_step_is_dropped_by_the_stop() {
        record_and_replay_a_loop_and_its_stopper(false, StopForm::Raced, First::Nothing, true, false).await;
    }

    /// The same, on a ticker.
    #[tokio::test(flavor = "current_thread")]
    #[should_panic(expected = "the replay stopped at")]
    async fn before_913_a_raced_tick_is_dropped_by_the_stop() {
        record_and_replay_a_loop_and_its_stopper(true, StopForm::Raced, First::Nothing, true, false).await;
    }

    /// Before #913, a strict read first (F3): the arbiter does not hold it, so it meets the loop's recorded wait
    /// at once.
    #[tokio::test(flavor = "current_thread")]
    #[should_panic(expected = "replay diverged")]
    async fn before_913_a_raced_grid_step_meets_the_stoppers_strict_read() {
        record_and_replay_a_loop_and_its_stopper(false, StopForm::Raced, First::WallRead, true, false).await;
    }

    /// A bound of 60 ms on work that ends after `ends_after` ms, waking its waiter `wakes` times before; a recorded read of
    /// the wall follows. Answers whether the work ended in time. `old`: as the waits were written before #833.
    async fn work_under_a_bound(ends_after: u64, wakes: u64, old: bool) -> bool {
        let (tx, mut rx) = tokio::sync::watch::channel(0u64);
        let work = tokio::spawn(async move {
            for n in 1..=wakes {
                tokio::time::sleep(std::time::Duration::from_millis(ends_after / (wakes + 1))).await;
                tx.send_replace(n);
            }
            tokio::time::sleep(std::time::Duration::from_millis(ends_after / (wakes + 1))).await;
            tx.send_replace(u64::MAX);
            tx.closed().await;
        });
        let started = mono_instant();
        let mut bound = deadline_ms("bound", 60);
        let ended = loop {
            if *rx.borrow_and_update() == u64::MAX { break true; }
            if old {
                let left = std::time::Duration::from_millis(60).saturating_sub(started.elapsed());
                if left.is_zero() { break false; }
                tokio::select! { _ = rx.changed() => {} _ = sleep_ms("bound", left.as_millis() as u64) => {} }
            } else {
                if bound.unless(rx.changed()).await.is_none() { break false; }
            }
        };
        let _ = wall_now_ms();
        drop(rx);
        let _ = work.await;
        ended
    }

    async fn record_and_replay_work_under_a_bound(ends_after: u64, wakes: u64, old: bool, paused: bool) {
        install_recording();
        let ended = work_under_a_bound(ends_after, wakes, old).await;
        let trace = installed::take().expect("installed").kernel.trace().clone();
        assert_eq!(ended, ends_after < 60, "the case is not the one meant");
        assert_eq!(trace.to_text().matches("\tbound").count(), usize::from(!ended), "one entry for a bound that ran out, none for one that did not:\n{}", trace.to_text());
        install_replaying_trace(trace.clone());
        if paused { pause_clock_for_replay(); }
        let again = work_under_a_bound(ends_after, wakes, old).await;
        let ctx = installed::take().expect("installed");
        if paused { resume_clock_after_replay(); }
        assert_eq!(again, ended, "the replay had another outcome");
        assert!(ctx.kernel.is_exhausted(), "the replay stopped at {} of {} recorded choices:\n{}", ctx.kernel.position(), trace.len(), trace.to_text());
    }

    /// **#833: a bounded wait replays as recorded**, whoever won it and however often its loop came round, on a paused clock
    /// and on the real one.
    #[tokio::test(flavor = "current_thread")]
    async fn a_bounded_wait_replays_whoever_won_it() {
        for paused in [true, false] {
            for (ends_after, wakes) in [(12, 0), (12, 2), (240, 0), (120, 3)] {
                record_and_replay_work_under_a_bound(ends_after, wakes, false, paused).await;
            }
        }
    }

    /// Record `run` and replay it, each on this thread: both outcomes. `run` hears whether it is the replay.
    async fn twice<T, F: std::future::Future<Output = T>>(paused: bool, run: impl Fn(bool) -> F) -> (T, T) {
        install_recording();
        let recorded = run(false).await;
        let trace = installed::take().expect("installed").kernel.trace().clone();
        install_replaying_trace(trace.clone());
        if paused { pause_clock_for_replay(); }
        let replayed = run(true).await;
        let ctx = installed::take().expect("installed");
        if paused { resume_clock_after_replay(); }
        assert!(ctx.kernel.is_exhausted(), "the replay stopped at {} of {} recorded choices:\n{}", ctx.kernel.position(), trace.len(), trace.to_text());
        (recorded, replayed)
    }

    /// Wait for work of `ends_after` ms under a bound of `ms`, as the loops of the node do.
    async fn ended_in_time(ms: u64, work: impl std::future::Future<Output = ()> + Send + 'static) -> bool {
        let (tx, mut rx) = tokio::sync::watch::channel(false);
        tokio::spawn(async move { work.await; tx.send_replace(true); tx.closed().await; });
        let mut bound = deadline_ms("b", ms);
        loop {
            if *rx.borrow_and_update() { return true; }
            if bound.unless(rx.changed()).await.is_none() { return false; }
        }
    }

    /// **A bound that ran out in the recording runs out in the replay, though the work takes no time there.** Seen failing first: the
    /// loop read its state again after the bound and answered "ended", with no divergence.
    #[tokio::test(flavor = "current_thread")]
    async fn a_bound_replays_over_work_that_was_slow_on_the_wall() {
        for paused in [true, false] {
            let (recorded, replayed) = twice(paused, |replaying| ended_in_time(60, async move {
                tokio::time::sleep(std::time::Duration::from_millis(10)).await;
                if !replaying { std::thread::sleep(std::time::Duration::from_millis(80)); }
                tokio::time::sleep(std::time::Duration::from_millis(10)).await;
            })).await;
            assert_eq!((recorded, replayed), (false, false), "paused {paused}");
        }
    }

    /// **Bounds of one site that wait at once each replay their own outcome.** Seen failing first with the number left out of the stream:
    /// one that the work beat took another's running out.
    #[tokio::test(flavor = "current_thread")]
    async fn bounds_of_one_site_that_wait_at_once_replay_their_own_outcomes() {
        for paused in [true, false] {
            let (recorded, replayed) = twice(paused, |_| async {
                let waits: Vec<_> = [10u64, 400, 20, 30, 400].into_iter()
                    .map(|ms| tokio::spawn(ended_in_time(150, tokio::time::sleep(std::time::Duration::from_millis(ms))))).collect();
                let mut ended = Vec::new();
                for w in waits { ended.push(w.await.unwrap_or_else(|e| std::panic::resume_unwind(e.into_panic()))); }
                ended
            }).await;
            assert_eq!(recorded, [true, false, true, true, false], "the case is not the one meant");
            assert_eq!(replayed, recorded, "paused {paused}");
        }
    }

    /// **Two bounds waited for together** run out in the recorded order, each once, and then the other side is waited for.
    #[tokio::test(flavor = "current_thread")]
    async fn the_first_of_two_bounds_replays_in_order() {
        for paused in [true, false] {
            let (recorded, replayed) = twice(paused, |_| async {
                let (mut late, mut soon) = (deadline_ms("late", 60), deadline_ms("soon", 20));
                let mut work = tokio::spawn(tokio::time::sleep(std::time::Duration::from_millis(120)));
                let mut seen = Vec::new();
                loop {
                    let first = first_of(&mut [&mut late, &mut soon], &mut work).await;
                    seen.push(match first { super::First::Other(_) => "work", super::First::Ran(0) => "late", super::First::Ran(_) => "soon" });
                    if seen.last() == Some(&"work") { return seen; }
                }
            }).await;
            assert_eq!(recorded, ["soon", "late", "work"]);
            assert_eq!(replayed, recorded, "paused {paused}");
        }
    }

    /// Replay `text` with a bound of 30 ms over work that never ends.
    async fn a_bound_over_no_work(text: &str, paused: bool) {
        install_replaying(text);
        if paused { pause_clock_for_replay(); }
        GIVE_UP_AFTER.with(|g| g.set(std::time::Duration::from_millis(300)));
        let _ = deadline_ms("b", 30).unless(std::future::pending::<()>()).await;
    }

    /// **A replay whose work does not come gives up by name**, where it waited for ever: on a trace that goes on without it.
    #[tokio::test(flavor = "current_thread")]
    #[should_panic(expected = "no sleep(30ms) on `b#1`")]
    async fn work_the_recording_saw_end_and_the_replay_does_not_diverges_by_name() {
        install_recording();
        let _ = wall_now_ms();
        let text = installed::take().expect("installed").kernel.trace().to_text();
        a_bound_over_no_work(&text, true).await;
    }

    /// The same, on a trace that stops before the bound, and on the machine's own clock.
    #[tokio::test(flavor = "current_thread")]
    #[should_panic(expected = "Recorded next: nothing")]
    async fn a_recording_that_stops_before_a_bound_diverges_by_name() {
        a_bound_over_no_work("", false).await;
    }

    /// A recording older than the numbers is refused by its stream's name, at once.
    #[tokio::test(flavor = "current_thread")]
    #[should_panic(expected = "waits on `b` with no number")]
    async fn a_recording_older_than_the_numbers_is_refused_by_name() {
        install_recording();
        sleep_ms("b", 30).await;
        let text = installed::take().expect("installed").kernel.trace().to_text();
        a_bound_over_no_work(&text, true).await;
    }

    /// Before #833: the work ended first, so the recording has no sleep, and an unpaused replay asks for one.
    #[tokio::test(flavor = "current_thread")]
    #[should_panic(expected = "replay diverged")]
    async fn before_833_a_bound_the_work_beat_diverges_on_an_unpaused_replay() {
        record_and_replay_work_under_a_bound(12, 0, true, false).await;
    }

    /// Before #833: the bound ran out after its loop had come round, and `left` is another number in the replay.
    #[tokio::test(flavor = "current_thread")]
    #[should_panic(expected = "replay diverged")]
    async fn before_833_a_bound_that_ran_out_asks_for_another_span() {
        record_and_replay_work_under_a_bound(120, 3, true, true).await;
    }

    /// **The stopper's wait is replay-only** (#913's review). The recording's thread is held while the loop's wait
    /// and another task's fall due, and the stopper asks with no poll in between, so neither ran. With the ask
    /// synchronous, its stop point and its strict read are recorded first and the other wait after; the replay's
    /// stopper waits for the loop
    /// (decided at its previous wait, so at once), and the arbiter orders the rest. The sibling waits in the
    /// recording too.
    #[tokio::test(flavor = "current_thread")]
    async fn a_stopper_that_asks_without_an_await_keeps_its_section_whole() {
        for ticker in [false, true] {
            record_and_replay_a_loop_and_its_stopper(ticker, StopForm::Recorded, First::WallRead, false, true).await;
        }
    }

    /// The plant for the test above, the scoping plan's first form: a stopper that waits for the loop's answer in
    /// the recording as well hands the scheduler a turn inside what was its synchronous section, the other task's
    /// overdue wait is recorded in it, and the replay's strict read — the other wait 89 ms away on the paused
    /// clock — meets it.
    #[tokio::test(flavor = "current_thread")]
    #[should_panic(expected = "replay diverged")]
    async fn a_stopper_that_waits_while_recording_opens_its_section_to_other_tasks() {
        record_and_replay_a_loop_and_its_stopper(false, StopForm::WaitedEverywhere, First::WallRead, false, true).await;
    }

    /// A loop cut off before it decided — its task aborted, as a cut node's runtime is dropped, with no stop
    /// recorded. A replay's loop finds nothing more of its stream, waits for a stop, and consumes nothing; it does
    /// not panic. Grid and ticker.
    #[tokio::test(flavor = "current_thread")]
    async fn a_loop_cut_off_before_its_stop_replays_without_a_stop() {
        async fn cut(ticker: bool) {
            let (_stop_tx, stop_rx) = tokio::sync::watch::channel(false);
            let the_loop = tokio::spawn(async move {
                let mut grid = sleep_grid_ms("loop", LOOP_MS);
                let mut tick = interval_ms("loop", LOOP_MS, tokio::time::MissedTickBehavior::Skip);
                loop {
                    let mut rx = stop_rx.clone();
                    let stop = async move { let _ = rx.wait_for(|v| *v).await; };
                    let waited = if ticker { tick.tick_or_stop(stop, || {}).await } else { grid.step_or_stop(stop, || {}).await };
                    if waited == Waited::Stopped {
                        break;
                    }
                }
            });
            sleep_ms("one", ONE_MS).await;
            the_loop.abort();
            match the_loop.await {
                Err(e) if e.is_panic() => std::panic::resume_unwind(e.into_panic()),
                _ => {}
            }
        }
        for ticker in [false, true] {
            install_recording();
            cut(ticker).await;
            let trace = installed::take().expect("installed").kernel.trace().clone();
            assert!(!trace.to_text().contains("stop("), "no stop recorded: {}", trace.to_text());
            install_replaying_trace(trace);
            pause_clock_for_replay();
            cut(ticker).await;
            let ctx = installed::take().expect("installed");
            resume_clock_after_replay();
            assert!(ctx.kernel.is_exhausted(), "every recorded choice was consumed");
        }
    }

    fn install_replaying_trace(trace: mycelium_sim::trace::Trace) {
        installed::install(SimContext {
            kernel:  Kernel::replaying(trace),
            sources: Sources::seeded(9, 1_789_000_000_000),
            node:    "n1".into(),
            offsets: Default::default(),
        });
    }

    /// **The scheduler seam's first arm** (inventory §3.1): with tokio's clock paused, a replayed
    /// wait is *ordering information* again. Two tasks spawned longest-first complete shortest-first
    /// in the recording; the replay reproduces that order instead of resuming them in spawn order.
    ///
    /// The plant is the sibling test below: the same trace, the same replay, without the pause —
    /// which diverges. Without that pair this test would pass on a replay that had simply kept
    /// spawn order and happened to agree.
    #[tokio::test]
    async fn a_paused_clock_replays_two_waits_in_the_recorded_order() {
        install_recording();
        two_waits().await;
        let trace = installed::take().expect("installed").kernel.trace().clone();
        assert!(trace.len() >= 2, "both waits were recorded: {}", trace.len());

        install_replaying_trace(trace);
        pause_clock_for_replay();
        two_waits().await;
        installed::take();
    }

    /// The plant for the test above: the identical replay with the clock left running collapses
    /// every wait to one yield, so the tasks resume in spawn order — long first — and the second
    /// request diverges from the recording. This is what every whole-node replay did before the
    /// first arm existed.
    #[tokio::test]
    #[should_panic(expected = "replay diverged")]
    async fn without_the_paused_clock_the_same_two_waits_diverge() {
        install_recording();
        two_waits().await;
        let trace = installed::take().expect("installed").kernel.trace().clone();

        install_replaying_trace(trace);
        two_waits().await;
    }

    fn install_replaying(text: &str) {
        let trace = mycelium_sim::trace::Trace::parse(text).expect("the trace round-trips");
        installed::install(SimContext {
            kernel:  Kernel::replaying(trace),
            sources: Sources::seeded(9, 1_789_000_000_000),
            node:    "n1".into(),
            offsets: Default::default(),
        });
    }

    /// **A recorded sleep advances simulated time by its duration** — in `Record` too, because
    /// under a kernel the clocks are `Sources`, and a wait that left them still would make the
    /// recording disagree with the real sleep that just happened.
    #[tokio::test(flavor = "current_thread")]
    async fn a_recorded_sleep_advances_simulated_time_by_its_duration() {
        install_recording();
        let w1 = wall_now_ms();
        let m1 = mono_now_ns();
        sleep_ms("t/converge", 20).await;
        let w2 = wall_now_ms();
        let m2 = mono_now_ns();
        let ctx = installed::take().expect("installed");

        // Each read steps its clock once; the sleep adds 20 ms between the reads.
        assert_eq!(w2 - w1, 20 + 1, "the wall clock elapsed the sleep, plus its own read step");
        assert_eq!(m2 - m1, 20_000_000 + 1_000_000, "and so did the monotonic clock");
        let timer = ctx
            .kernel
            .trace()
            .entries()
            .iter()
            .find(|c| c.kind == mycelium_sim::trace::ChoiceKind::Timer)
            .expect("a timer choice was written down");
        assert_eq!(timer.request, "sleep(20ms)");
        assert_eq!(timer.result, "20", "the recording's effective duration is the one asked for");
    }

    /// **A replayed sleep does not wall-wait.** The recording waited; the replay advances the
    /// simulated clocks by the recorded duration and yields once. This is what makes a 1 s
    /// converge sleep replayable in microseconds — and the property that would silently vanish if
    /// replay ever called the real timer.
    #[tokio::test(flavor = "current_thread")]
    async fn a_replayed_sleep_advances_the_clocks_without_waiting() {
        install_recording();
        let w1 = wall_now_ms();
        sleep_ms("t/converge", 150).await;
        let w2 = wall_now_ms();
        let text = installed::take().expect("installed").kernel.trace().to_text();
        assert_eq!(w2 - w1, 151);

        install_replaying(&text);
        let started = std::time::Instant::now();
        let r1 = wall_now_ms();
        sleep_ms("t/converge", 150).await;
        let r2 = wall_now_ms();
        let took = started.elapsed();
        installed::take();

        assert_eq!(r2 - r1, 151, "the replay's clocks elapsed exactly what the recording's did");
        assert!(
            took < std::time::Duration::from_millis(100),
            "but no wall time was spent waiting: {took:?}"
        );
    }

    /// **A bounded wait records its outcome**: nothing when it was answered, and `timeout(ms)` on its stage and number when it
    /// ran out — which a replay takes again at its place, on a machine that would have answered, while a wait the recording
    /// had answered is waited for past its bound.
    #[tokio::test(flavor = "current_thread")]
    async fn a_bounded_wait_replays_the_outcome_it_had() {
        use std::sync::atomic::{AtomicBool, Ordering::Relaxed};
        let (not, yes) = (AtomicBool::new(false), AtomicBool::new(true));
        let on = ["t/room", "t/answer"];
        install_recording();
        assert_eq!(timeout_nth(on, 0, 5_000, &not, async { 7 }).await, Some(7));
        assert_eq!(timeout_nth(on, 1, 20, &not, std::future::pending::<u8>()).await, None);
        assert_eq!(timeout_nth(on, 2, 20, &yes, std::future::pending::<u8>()).await, None);
        let after = wall_now_ms();
        let trace = installed::take().expect("installed").kernel.trace().to_text();
        assert_eq!(trace.matches("timeout(20ms)").count(), 2, "only those that ran out: {trace}");
        assert!(trace.contains("t/room#1") && trace.contains("t/answer#2"), "{trace}");

        install_replaying(&trace);
        let late = async { tokio::time::sleep(std::time::Duration::from_millis(30)).await; 7 };
        assert_eq!(timeout_nth(on, 0, 1, &not, late).await, Some(7), "answered in the recording");
        let sent = AtomicBool::new(false);
        assert_eq!(timeout_nth(on, 1, 20, &not, async { sent.store(true, Relaxed); 7 }).await, None, "no room in the recording");
        assert!(!sent.load(Relaxed), "nothing was handed over then, so nothing is now");
        assert_eq!(timeout_nth(on, 2, 20, &yes, async { sent.store(true, Relaxed); 7 }).await, None, "handed over and not answered");
        assert!(sent.load(Relaxed), "handed over then, so handed over now");
        assert_eq!(wall_now_ms(), after, "and the clocks elapsed both");
        installed::take();
    }

    /// **An authored timer result is honoured by the timer — and recorded clock reads still
    /// replay as recorded.** Both halves are pinned on purpose.
    ///
    /// The kernel checks a replay's *request* and supplies the recorded *result*, so editing a
    /// timer line to `0` or `5000` makes the replayed wait return that duration. What it does
    /// **not** do is change the clock reads recorded *after* the wait: in exact replay those are
    /// supplied from the trace too, so a read that followed a 20 ms sleep still says 20 ms later.
    ///
    /// That is the two-mode kernel's boundary, found by writing this test the other way first:
    /// **exact replay reproduces; it cannot explore.** Exploring 0 / exact / beyond means
    /// re-deriving the reads that follow an authored wait, which is *scenario replay* — the third
    /// mode the inventory names and the kernel does not yet have. When it lands, the second
    /// assertion here changes deliberately.
    #[tokio::test(flavor = "current_thread")]
    async fn an_authored_result_is_honoured_by_the_timer_but_recorded_reads_still_replay() {
        install_recording();
        let _ = wall_now_ms();
        sleep_ms("lock/converge", 20).await;
        let _ = wall_now_ms();
        let text = installed::take().expect("installed").kernel.trace().to_text();
        let recorded = mycelium_sim::trace::Trace::parse(&text).expect("the trace round-trips");

        for authored in [0u64, 20, 5000] {
            let mut schedule = mycelium_sim::trace::Trace::new();
            for c in recorded.entries() {
                let mut c = c.clone();
                if c.kind == mycelium_sim::trace::ChoiceKind::Timer {
                    c.result = authored.to_string();
                }
                schedule.push(c);
            }
            install_replaying(&schedule.to_text());
            let r1 = wall_now_ms();
            let effective = installed::timer_replay("sleep", "lock/converge", 20);
            let r2 = wall_now_ms();
            installed::take();

            assert_eq!(effective, authored, "the timer returns the authored duration");
            assert_eq!(
                r2 - r1,
                21,
                "but a recorded read is replayed, not re-derived: exact replay cannot explore"
            );
        }
    }

    /// A sleep that asks for a different duration than the recording is a **divergence**, printed
    /// with both sides — not a silently re-timed wait.
    #[test]
    fn a_sleep_that_differs_from_the_recording_is_a_divergence() {
        install_recording();
        installed::timer_record("sleep", "lock/converge", 20);
        let text = installed::take().expect("installed").kernel.trace().to_text();

        install_replaying(&text);
        let outcome = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| {
            installed::timer_replay("sleep", "lock/converge", 21)
        }));
        installed::take();

        let msg = match outcome {
            Err(payload) => payload.downcast_ref::<String>().cloned().unwrap_or_default(),
            Ok(v) => panic!("the replay accepted a different duration and returned {v}"),
        };
        assert!(
            msg.contains("sleep(20ms)") && msg.contains("sleep(21ms)"),
            "both sides are printed, so the reader sees what changed: {msg}"
        );
    }

    /// **A ticker records the nominal schedule**: an immediate first tick, then one period each —
    /// and the simulated clocks advance by exactly that, so a loop replays against the schedule it
    /// was written for.
    #[tokio::test(flavor = "current_thread")]
    async fn a_ticker_records_an_immediate_first_tick_then_one_period_each() {
        install_recording();
        let w1 = wall_now_ms();
        let mut t = interval_ms("t/tick", 30, tokio::time::MissedTickBehavior::Skip);
        t.tick().await;
        t.tick().await;
        t.tick().await;
        let w2 = wall_now_ms();
        let ctx = installed::take().expect("installed");

        // The first tick is immediate (contributes nothing), the next two one period each, plus the
        // read step.
        assert_eq!(w2 - w1, 30 + 30 + 1, "first tick immediate, then one period each, plus the read step");
        let ticks: Vec<&str> = ctx
            .kernel
            .trace()
            .entries()
            .iter()
            .filter(|c| c.kind == mycelium_sim::trace::ChoiceKind::Timer)
            .map(|c| c.request.as_str())
            .collect();
        assert_eq!(ticks, vec!["tick(0ms)", "tick(30ms)", "tick(30ms)"]);
    }

    /// **A replayed ticker does not wall-wait.** Two ticks of 150 ms took the recording ~150 ms;
    /// the replay advances the clocks the same and spends no wall time waiting.
    #[tokio::test(flavor = "current_thread")]
    async fn a_replayed_ticker_advances_the_clocks_without_waiting() {
        install_recording();
        let w1 = wall_now_ms();
        let mut t = interval_ms("t/tick", 150, tokio::time::MissedTickBehavior::Skip);
        t.tick().await;
        t.tick().await;
        let w2 = wall_now_ms();
        let text = installed::take().expect("installed").kernel.trace().to_text();
        assert_eq!(w2 - w1, 151);

        install_replaying(&text);
        let started = std::time::Instant::now();
        let r1 = wall_now_ms();
        let mut t = interval_ms("t/tick", 150, tokio::time::MissedTickBehavior::Skip);
        t.tick().await;
        t.tick().await;
        let r2 = wall_now_ms();
        let took = started.elapsed();
        installed::take();

        assert_eq!(r2 - r1, 151, "the replay's clocks elapsed what the recording's did");
        assert!(took < std::time::Duration::from_millis(100), "no wall wait: {took:?}");
    }

    /// One ticker of period 30 ms, polled first 20 ms after it was created, whose loop body takes 65 ms after its
    /// first tick and 5 ms after each later one: the offsets from the ticker's creation at which each tick returned.
    async fn ticker_completion_offsets(missed: tokio::time::MissedTickBehavior) -> Vec<u64> {
        let start = tokio::time::Instant::now();
        let mut t = interval_ms("t/missed", 30, missed);
        tokio::time::sleep(std::time::Duration::from_millis(20)).await;
        let mut out = Vec::new();
        for body_ms in [65, 5, 5, 5, 5] {
            t.tick().await;
            out.push(start.elapsed().as_millis() as u64);
            tokio::time::sleep(std::time::Duration::from_millis(body_ms)).await;
        }
        out
    }

    /// **A replayed ticker keeps tokio's next-deadline rules** (engineering review ER45, R26; extends ER33). Recorded
    /// on a paused clock, a ticker's ticks return when tokio's `Interval` says — anchored at the ticker's creation, and
    /// after a late tick the next deadline follows the missed-tick behaviour: `Burst` the grid, `Delay` one period from
    /// the late tick, `Skip` the next grid point after it. The replay kept one rule for all three, anchored at the first
    /// poll: one period after the previous deadline, whatever the behaviour, so 22 of the 23 production tickers (`Skip`
    /// or `Delay`) replayed their ticks at times the recording never had (the decision order held; the times did not).
    ///
    /// Seen failing first on the unfixed code: every behaviour moved, the 20 ms before the first poll shifting the
    /// whole grid, and `Skip` and `Delay` also differing after the late tick.
    #[tokio::test(flavor = "current_thread")]
    async fn a_replayed_ticker_keeps_tokios_next_deadline_rules() {
        use tokio::time::MissedTickBehavior::{Burst, Delay, Skip};
        let mut moved = Vec::new();
        for missed in [Burst, Delay, Skip] {
            install_recording();
            tokio::time::pause();
            let recorded = ticker_completion_offsets(missed).await;
            tokio::time::resume();
            let trace = installed::take().expect("installed").kernel.trace().clone();

            install_replaying_trace(trace);
            pause_clock_for_replay();
            let replayed = ticker_completion_offsets(missed).await;
            resume_clock_after_replay();
            let ctx = installed::take().expect("installed");
            assert!(ctx.kernel.is_exhausted(), "{missed:?}: every recorded tick was consumed");
            if replayed != recorded {
                moved.push(format!("{missed:?}: recorded {recorded:?}, replayed {replayed:?}"));
            }
        }
        assert!(moved.is_empty(), "replayed tick times differ from the recording:\n{}", moved.join("\n"));
    }

    /// **A sleep and a tick of the same length are different decisions.** A recorded sleep replayed
    /// as a tick diverges — the op is in the request — so a trace can never replay a periodic loop
    /// from a one-off wait, or the reverse.
    /// A deferral is a decision: `reset_after_ms` makes the next recorded tick carry the deferral
    /// as its nominal wait, so a trace shows where a loop chose to wait, and the period resumes
    /// after it. Without this the snapshot loop's 30 s "defer while opaque" would replay as one
    /// ordinary period.
    #[tokio::test]
    async fn a_deferred_tick_records_the_deferral_then_resumes_the_period() {
        install_recording();
        let mut t = interval_ms("t/snap", 20, tokio::time::MissedTickBehavior::Skip);
        t.tick().await; // immediate: tick(0ms)
        t.reset_after_ms(5);
        t.tick().await; // the deferral: tick(5ms)
        t.tick().await; // the period again: tick(20ms)
        let text = installed::take().expect("installed").kernel.trace().to_text();
        let pos = |s: &str| text.find(s).unwrap_or_else(|| panic!("{s} not in trace:\n{text}"));
        assert!(pos("tick(0ms)") < pos("tick(5ms)") && pos("tick(5ms)") < pos("tick(20ms)"), "{text}");
    }

    #[test]
    fn a_sleep_replayed_as_a_tick_is_a_divergence() {
        install_recording();
        installed::timer_record("sleep", "t/x", 20);
        let text = installed::take().expect("installed").kernel.trace().to_text();

        install_replaying(&text);
        let outcome = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| {
            installed::timer_replay("tick", "t/x", 20)
        }));
        installed::take();

        let msg = match outcome {
            Err(payload) => payload.downcast_ref::<String>().cloned().unwrap_or_default(),
            Ok(v) => panic!("a tick was accepted for a recorded sleep and returned {v}"),
        };
        assert!(msg.contains("sleep(20ms)") && msg.contains("tick(20ms)"), "{msg}");
    }

    #[test]
    fn a_recorded_clock_read_comes_from_the_kernel_and_is_written_down() {
        install_recording();
        let a = wall_now_ms();
        let b = wall_now_ms();
        let ctx = installed::take().expect("installed");

        assert_eq!(a, 1_789_000_000_000, "the seeded source, not the machine's clock");
        assert_eq!(b, a + 1, "and it advances deterministically");
        assert_eq!(ctx.kernel.trace().len(), 2, "both reads are in the trace");
    }

    /// The monotonic clock is a **separate** stream from the wall clock, and interleaving the two
    /// must not make either read the other's value. They measure different things — an epoch and an
    /// interval — and a trace that merged them would be unreadable by anyone debugging from it.
    #[test]
    fn the_monotonic_clock_is_not_the_wall_clock() {
        install_recording();
        let w1 = wall_now_ms();
        let m1 = mono_now_ns();
        let w2 = wall_now_ms();
        let m2 = mono_now_ns();
        let ctx = installed::take().expect("installed");

        assert_eq!(w1, 1_789_000_000_000, "the seeded wall source");
        assert_eq!(w2, w1 + 1, "the wall clock advanced by its own step");
        assert_eq!(m2 - m1, 1_000_000, "the monotonic clock advanced by its own step, not the wall's");
        assert_eq!(m1, MONO_ORIGIN_NS, "the run's origin, and the kernel agrees with production");
        assert!(m1 < 1_700_000_000_000_000_000, "nothing like an epoch reading");
        assert_eq!(ctx.kernel.trace().len(), 4, "all four reads are in the trace");
    }

    /// **A point before the run began is representable.** `Instant` has this property — on both
    /// platforms it is internally offset, so `Instant::now() - 600s` is fine however young the
    /// process is — and a bare "nanoseconds since we started" would not. Kept as a property of this
    /// clock for any caller that subtracts a window from a fresh reading; the caller that first
    /// needed it (`SignalLog::seed`) is back on `Instant` and no longer does.
    #[test]
    fn the_monotonic_origin_leaves_room_to_point_before_the_run_began() {
        installed::take();
        let now = mono_now_ns();
        let a_year = 365u64 * 24 * 60 * 60 * 1_000_000_000;
        assert!(
            now >= a_year,
            "a window subtracted from a fresh reading must not clamp: {now} < {a_year}"
        );
        // The case that motivated it: ten minutes before a process that is milliseconds old.
        let ten_minutes = 600u64 * 1_000_000_000;
        assert_eq!(
            mono_between(now - ten_minutes, now),
            std::time::Duration::from_secs(600),
            "ten minutes before now is exactly ten minutes ago, not clamped to zero"
        );
    }

    /// Without a kernel the seam is the real monotonic clock — an interval that only goes forward.
    #[test]
    fn the_monotonic_seam_falls_back_to_a_real_monotonic_reading() {
        installed::take();
        let a = mono_now_ns();
        let b = mono_now_ns();
        assert!(b >= a, "a monotonic clock never goes backwards");
        // An hour past the origin at most: this counts from process start (plus the origin offset),
        // not from the epoch.
        assert!(
            a - MONO_ORIGIN_NS < 60 * 60 * 1_000_000_000,
            "since this process started, not since the epoch"
        );
    }

    /// The replay returns the recorded values, whatever the machine's clock says.
    #[test]
    fn a_replayed_clock_read_returns_the_recorded_value() {
        install_recording();
        let recorded = (wall_now_ms(), wall_now_ms());
        let ctx = installed::take().expect("installed");

        installed::install(SimContext {
            kernel:  Kernel::replaying(ctx.kernel.trace().clone()),
            // A different seed: if the value came from here rather than the trace, it would differ.
            sources: Sources::seeded(12345, 0),
            node:    "n1".into(),
            offsets: Default::default(),
        });
        assert_eq!((wall_now_ms(), wall_now_ms()), recorded);
        installed::take();
    }

    /// Most tests in this repository never install a kernel, and they must keep working.
    #[test]
    fn with_no_kernel_installed_the_real_clock_is_read() {
        installed::take();
        assert!(wall_now_ms() > 1_700_000_000_000, "a real epoch-ms reading");
    }

    /// **The reason the streams are named.** Two subsystems on one generator are coupled: a new
    /// draw in one shifts every later value in the other, and a scenario replay of changed code
    /// then diverges *everywhere* rather than at the change. Checked through the seam, not the
    /// kernel's API, because the seam is what production calls.
    #[test]
    fn a_nonce_draw_does_not_move_a_shedding_roll() {
        let roll = |extra_nonces: usize| {
            installed::install(SimContext {
                kernel:  Kernel::recording(),
                sources: Sources::seeded(4242, 0),
                node:    "n1".into(),
                offsets: Default::default(),
            });
            for _ in 0..extra_nonces {
                rng_u64_from("nonce", 1);
            }
            let r = rng_f32("shed");
            installed::take();
            r
        };
        assert_eq!(roll(0), roll(5), "five extra nonces must not change the shedding roll");
    }

    /// `fastrand::f32()` is in `[0,1)` and the shedding code relies on it: a fill of `0.0` must
    /// *always* shed, which is only true if the roll can never reach `1.0`. A seam that could
    /// return `1.0` would break a property production already depends on.
    #[test]
    fn a_shedding_roll_is_never_one() {
        installed::install(SimContext {
            kernel:  Kernel::recording(),
            sources: Sources::seeded(7, 0),
            node:    "n1".into(),
            offsets: Default::default(),
        });
        for _ in 0..2_000 {
            let r = rng_f32("shed");
            assert!((0.0..1.0).contains(&r), "roll {r} outside [0,1)");
        }
        installed::take();
    }

    /// A nonce is drawn at or above its floor — the property the call sites rely on
    /// (`fastrand::u64(1..)`: never zero).
    #[test]
    fn a_nonce_respects_its_floor() {
        installed::install(SimContext {
            kernel:  Kernel::recording(),
            sources: Sources::seeded(11, 0),
            node:    "n1".into(),
            offsets: Default::default(),
        });
        for _ in 0..1_000 {
            assert!(rng_u64_from("nonce", 1) >= 1, "a nonce must never be zero");
        }
        installed::take();
    }

    /// Each install has an epoch of its own and none outlives its kernel (ER3-F1): what a companion keeps per kernel
    /// starts again at each install, and a thread with no kernel reads 0, as a shipped build does.
    #[test]
    fn each_kernel_install_has_its_own_epoch() {
        assert_eq!(kernel_epoch(), 0, "no kernel installed");
        let ctx = |seed| SimContext { kernel: Kernel::recording(), sources: Sources::seeded(seed, 0), node: "n1".into(), offsets: Default::default() };
        installed::install(ctx(1));
        let first = kernel_epoch();
        installed::install(ctx(2));
        let second = kernel_epoch();
        installed::take();
        assert!(first != 0 && second != 0 && first != second, "epochs {first}, {second}");
        assert_eq!(kernel_epoch(), 0, "a taken kernel leaves no epoch");
    }

    /// And the draws replay: a recorded nonce comes back as itself, not as a fresh number.
    #[test]
    fn recorded_draws_replay_as_themselves() {
        installed::install(SimContext {
            kernel:  Kernel::recording(),
            sources: Sources::seeded(3, 0),
            node:    "n1".into(),
            offsets: Default::default(),
        });
        let recorded: Vec<u64> = (0..4).map(|_| rng_u64_from("nonce", 1)).collect();
        let ctx = installed::take().expect("installed");

        installed::install(SimContext {
            kernel:  Kernel::replaying(ctx.kernel.trace().clone()),
            // A different seed: a fresh draw would differ, a replayed one cannot.
            sources: Sources::seeded(999, 0),
            node:    "n1".into(),
            offsets: Default::default(),
        });
        let replayed: Vec<u64> = (0..4).map(|_| rng_u64_from("nonce", 1)).collect();
        installed::take();
        assert_eq!(recorded, replayed);
    }

    /// A shuffle is **one draw per step**, not one opaque call. A single call would record nothing
    /// the kernel could compare, so a changed shuffle would replay as identical — which is the
    /// failure the whole harness exists to make impossible.
    #[test]
    fn a_shuffle_is_one_recorded_draw_per_step_and_replays_identically() {
        installed::install(SimContext {
            kernel:  Kernel::recording(),
            sources: Sources::seeded(5, 0),
            node:    "n1".into(),
            offsets: Default::default(),
        });
        let mut v: Vec<u32> = (0..8).collect();
        rng_shuffle("select", &mut v);
        let ctx = installed::take().expect("installed");
        let recorded = v.clone();

        // Seven steps for eight elements — Fisher-Yates, one draw each.
        assert_eq!(ctx.kernel.trace().len(), 7, "one draw per step, visible to the kernel");

        installed::install(SimContext {
            kernel:  Kernel::replaying(ctx.kernel.trace().clone()),
            sources: Sources::seeded(4242, 0), // a different seed: a fresh shuffle would differ
            node:    "n1".into(),
            offsets: Default::default(),
        });
        let mut again: Vec<u32> = (0..8).collect();
        rng_shuffle("select", &mut again);
        installed::take();
        assert_eq!(again, recorded, "the replayed shuffle is the recorded one");
    }

    /// A one-element slice draws nothing — there is no decision to record.
    #[test]
    fn a_trivial_shuffle_records_no_decision() {
        installed::install(SimContext {
            kernel:  Kernel::recording(),
            sources: Sources::seeded(5, 0),
            node:    "n1".into(),
            offsets: Default::default(),
        });
        let mut one = [7u8];
        rng_shuffle("select", &mut one);
        let mut none: [u8; 0] = [];
        rng_shuffle("select", &mut none);
        let ctx = installed::take().expect("installed");
        assert_eq!(ctx.kernel.trace().len(), 0);
    }

    /// A channel with `cap` slots, already filled to the brim when `full` is set.
    fn chan(cap: usize) -> (tokio::sync::mpsc::Sender<u8>, tokio::sync::mpsc::Receiver<u8>) {
        tokio::sync::mpsc::channel(cap)
    }

    /// **A dropped frame replays as a dropped frame.** Channel saturation is the kind of thing a
    /// test normally has to provoke by timing and then hope for; recorded, it is just a fact of the
    /// run — the replay reproduces the drop without the channel needing to be full again.
    #[test]
    fn a_full_channel_replays_as_full_even_when_the_replays_channel_has_room() {
        let (tx, _rx) = chan(1);
        tx.try_send(1).expect("fill the one slot");

        installed::install(SimContext {
            kernel:  Kernel::recording(),
            sources: Sources::seeded(2, 0),
            node:    "n1".into(),
            offsets: Default::default(),
        });
        // Genuinely full: the recording captures a real drop.
        assert_eq!(chan_try_send("gossip/shard2", &tx, 2), ChanVerdict::Full);
        let ctx = installed::take().expect("installed");

        // The replay's channel has room — and must still drop, because the recording did.
        let (tx2, _rx2) = chan(8);
        installed::install(SimContext {
            kernel:  Kernel::replaying(ctx.kernel.trace().clone()),
            sources: Sources::seeded(2, 0),
            node:    "n1".into(),
            offsets: Default::default(),
        });
        assert_eq!(chan_try_send("gossip/shard2", &tx2, 2), ChanVerdict::Full);
        installed::take();
        assert_eq!(tx2.capacity(), 8, "the replayed drop did not consume a slot");
    }

    /// **A sender past a bound of its own is told `Full` though the channel has room, and a replay tells it the same** (#1079),
    /// whatever its bound says then. A closed channel is closed to it.
    #[test]
    fn a_sender_past_its_own_bound_is_recorded_as_any_other() {
        let run = |kernel: Kernel, rooms: [bool; 3]| {
            let (tx, rx) = chan(64);
            installed::install(SimContext { kernel, sources: Sources::seeded(2, 0), node: "n1".into(), offsets: Default::default() });
            let said = rooms.map(|room| chan_try_send_within("journal", &tx, 1, room));
            drop(rx);
            (said, chan_try_send_within("journal", &tx, 9, false), installed::take().expect("installed"))
        };
        use ChanVerdict::{Closed, Full, Sent};
        let recorded = run(Kernel::recording(), [true, false, true]);
        assert_eq!((recorded.0, recorded.1), ([Sent, Full, Sent], Closed));
        let replayed = run(Kernel::replaying(recorded.2.kernel.trace().clone()), [true, true, true]);
        assert_eq!((replayed.0, replayed.1), (recorded.0, recorded.1));
    }

    /// A recorded send really delivers on replay — a channel's effect is in-process, and the replay
    /// is reproducing that process.
    #[test]
    fn a_recorded_send_really_delivers_on_replay() {
        let (tx, mut rx) = chan(4);
        installed::install(SimContext {
            kernel:  Kernel::recording(),
            sources: Sources::seeded(2, 0),
            node:    "n1".into(),
            offsets: Default::default(),
        });
        assert_eq!(chan_try_send("gossip/shard0", &tx, 7), ChanVerdict::Sent);
        let ctx = installed::take().expect("installed");
        assert_eq!(rx.try_recv().ok(), Some(7));

        let (tx2, mut rx2) = chan(4);
        installed::install(SimContext {
            kernel:  Kernel::replaying(ctx.kernel.trace().clone()),
            sources: Sources::seeded(2, 0),
            node:    "n1".into(),
            offsets: Default::default(),
        });
        assert_eq!(chan_try_send("gossip/shard0", &tx2, 7), ChanVerdict::Sent);
        installed::take();
        assert_eq!(rx2.try_recv().ok(), Some(7), "the replayed send must actually arrive");
    }

    /// Per-shard streams: a drop on shard 2 and a drop on shard 5 are different events, and a trace
    /// that merged them could not tell a reader which key stopped propagating.
    #[test]
    fn shards_are_separate_streams() {
        let (tx, _rx) = chan(4);
        installed::install(SimContext {
            kernel:  Kernel::recording(),
            sources: Sources::seeded(2, 0),
            node:    "n1".into(),
            offsets: Default::default(),
        });
        chan_try_send("gossip/shard2", &tx, 1);
        chan_try_send("gossip/shard5", &tx, 2);
        let ctx = installed::take().expect("installed");
        let streams: Vec<String> =
            ctx.kernel.trace().entries().iter().map(|e| e.stream.clone()).collect();
        assert_eq!(streams, vec!["gossip/shard2", "gossip/shard5"]);
    }

    /// The recording delivered a frame the replay cannot: the replay's channel state has departed,
    /// and that is a divergence rather than a frame quietly lost.
    #[test]
    #[should_panic(expected = "replay diverged at chan")]
    fn a_replayed_send_that_finds_the_channel_full_diverges() {
        let (tx, _rx) = chan(4);
        installed::install(SimContext {
            kernel:  Kernel::recording(),
            sources: Sources::seeded(2, 0),
            node:    "n1".into(),
            offsets: Default::default(),
        });
        chan_try_send("gossip/shard0", &tx, 1);
        let ctx = installed::take().expect("installed");

        // A replay whose channel is full where the recording's was not.
        let (tx2, _rx2) = chan(1);
        tx2.try_send(99).expect("fill it");
        installed::install(SimContext {
            kernel:  Kernel::replaying(ctx.kernel.trace().clone()),
            sources: Sources::seeded(2, 0),
            node:    "n1".into(),
            offsets: Default::default(),
        });
        chan_try_send("gossip/shard0", &tx2, 1);
    }

    fn tmp(name: &str) -> std::path::PathBuf {
        use std::sync::atomic::{AtomicU64, Ordering};
        static N: AtomicU64 = AtomicU64::new(0);
        let d = std::env::temp_dir().join(format!(
            "sim-seam-{name}-{}-{}",
            std::process::id(),
            N.fetch_add(1, Ordering::Relaxed)
        ));
        let _ = std::fs::remove_dir_all(&d);
        std::fs::create_dir_all(&d).expect("mkdir");
        d.join("wal.bin")
    }

    async fn open(path: &std::path::Path) -> tokio::fs::File {
        tokio::fs::OpenOptions::new()
            .create(true)
            .append(true)
            .open(path)
            .await
            .expect("open")
    }

    /// A write and its sync are two effects, and the trace says so in order. That ordering *is* the
    /// durability property: a record is durable only once the sync returns.
    #[tokio::test]
    async fn a_write_and_its_sync_are_two_ordered_effects_in_the_trace() {
        install_recording();
        let path = tmp("ordered");
        let mut f = open(&path).await;
        fs_write_all(&mut f, "wal.bin", b"record-one").await.expect("write");
        fs_sync_data(&f, "wal.bin").await.expect("sync");
        let ctx = installed::take().expect("installed");

        let ops: Vec<String> =
            ctx.kernel.trace().entries().iter().map(|e| e.request.clone()).collect();
        assert_eq!(ops.len(), 2);
        assert!(ops[0].starts_with("write_all"), "{:?}", ops[0]);
        assert!(ops[1].starts_with("sync_data"), "{:?}", ops[1]);
        assert!(ops[0].contains("off=0"), "the first append is at the start of the file");
    }

    /// **The property the trace buys us today.** Losing the sync is a divergence — before the
    /// storage model of PR 4 can simulate the power loss it would expose, the *sequence* already
    /// catches its removal.
    #[tokio::test]
    #[should_panic(expected = "replay diverged")]
    async fn dropping_the_sync_diverges_from_the_recording() {
        install_recording();
        let path = tmp("nosync");
        let mut f = open(&path).await;
        fs_write_all(&mut f, "wal.bin", b"record-one").await.expect("write");
        fs_sync_data(&f, "wal.bin").await.expect("sync");
        fs_write_all(&mut f, "wal.bin", b"record-two").await.expect("write");
        let ctx = installed::take().expect("installed");

        installed::install(SimContext {
            kernel:  Kernel::replaying(ctx.kernel.trace().clone()),
            sources: Sources::seeded(9, 0),
            node:    "n1".into(),
            offsets: Default::default(),
        });
        let path2 = tmp("nosync-replay");
        let mut f2 = open(&path2).await;
        fs_write_all(&mut f2, "wal.bin", b"record-one").await.expect("matches");
        // The sync is gone — exactly the regression v2.4.4 guards against, one layer up.
        let _ = fs_write_all(&mut f2, "wal.bin", b"record-two").await;
    }

    /// Replay **re-performs** a recorded successful write — the effect happens in both modes; only a
    /// recorded *failure* skips it. (This test was once `a_replayed_write_does_not_touch_the_disk`
    /// and checked the opposite against a read-only file, where a swallowed `EBADF` made it pass
    /// while measuring nothing — `docs/wiki/dev/history.md`.)
    #[tokio::test]
    async fn a_replayed_write_reperforms_the_effect_it_recorded() {
        install_recording();
        let path = tmp("replay-write");
        let mut f = open(&path).await;
        fs_write_all(&mut f, "wal.bin", b"payload").await.expect("write");
        let ctx = installed::take().expect("installed");
        drop(f);

        installed::install(SimContext {
            kernel:  Kernel::replaying(ctx.kernel.trace().clone()),
            sources: Sources::seeded(9, 0),
            node:    "n1".into(),
            offsets: Default::default(),
        });
        // A recorded **success** re-performs the effect — the module doc's "the effect happens in
        // both modes". Only a recorded *failure* skips it, which is what makes a fault sweep honest.
        let mut again = open(&path).await;
        fs_write_all(&mut again, "wal.bin", b"payload").await.expect("the replay re-performs it");
        installed::take();
    }

    /// Bytes that differ at the same length are a different write — the gate, reached through
    /// production's own path this time rather than the kernel's API.
    #[tokio::test]
    #[should_panic(expected = "replay diverged")]
    async fn changed_content_at_equal_length_diverges_through_the_production_path() {
        install_recording();
        let path = tmp("content");
        let mut f = open(&path).await;
        fs_write_all(&mut f, "wal.bin", b"AAAA").await.expect("write");
        let ctx = installed::take().expect("installed");

        installed::install(SimContext {
            kernel:  Kernel::replaying(ctx.kernel.trace().clone()),
            sources: Sources::seeded(9, 0),
            node:    "n1".into(),
            offsets: Default::default(),
        });
        let mut f2 = open(&tmp("content-replay")).await;
        let _ = fs_write_all(&mut f2, "wal.bin", b"BBBB").await;
    }

    /// **A recovery read that returns different bytes is a divergence.** This is the v2.4.3 class:
    /// a read whose result changed — there, an error mapped to an empty tail, so acknowledged
    /// records were truncated away. A harness that *supplied* the recorded bytes would have replayed
    /// straight past it; one that checks them stops.
    #[tokio::test]
    #[should_panic(expected = "replay diverged")]
    async fn a_recovery_read_returning_different_bytes_diverges() {
        let path = tmp("read");
        tokio::fs::write(&path, b"snapshot-AAAA").await.expect("write");

        install_recording();
        let got = fs_read(&path, "snapshot.bin").await.expect("read");
        assert_eq!(got, b"snapshot-AAAA");
        let ctx = installed::take().expect("installed");

        // Same length, different content — the disk changed under the replay.
        tokio::fs::write(&path, b"snapshot-BBBB").await.expect("rewrite");
        installed::install(SimContext {
            kernel:  Kernel::replaying(ctx.kernel.trace().clone()),
            sources: Sources::seeded(9, 0),
            node:    "n1".into(),
            offsets: Default::default(),
        });
        let _ = fs_read(&path, "snapshot.bin").await;
    }

    /// The same bytes replay cleanly — the check is on content, not on having read at all.
    #[tokio::test]
    async fn an_identical_recovery_read_replays_without_diverging() {
        let path = tmp("read-same");
        tokio::fs::write(&path, b"snapshot-AAAA").await.expect("write");

        install_recording();
        fs_read(&path, "snapshot.bin").await.expect("read");
        let ctx = installed::take().expect("installed");

        installed::install(SimContext {
            kernel:  Kernel::replaying(ctx.kernel.trace().clone()),
            sources: Sources::seeded(9, 0),
            node:    "n1".into(),
            offsets: Default::default(),
        });
        let again = fs_read(&path, "snapshot.bin").await.expect("read");
        installed::take();
        assert_eq!(again, b"snapshot-AAAA");
    }

    /// A replay asked for a read the recording never made: the run stops rather than inventing one.
    #[test]
    #[should_panic(expected = "replay diverged")]
    fn a_read_the_recording_never_made_stops_the_run() {
        install_recording();
        wall_now_ms();
        let ctx = installed::take().expect("installed");

        installed::install(SimContext {
            kernel:  Kernel::replaying(ctx.kernel.trace().clone()),
            sources: Sources::seeded(9, 0),
            node:    "n1".into(),
            offsets: Default::default(),
        });
        wall_now_ms(); // matches the one recorded read
        wall_now_ms(); // one more than was recorded — diverges
    }
}

/// The production arm's own gate. Deliberately **not** under `sim`: this pins what a shipped build
/// does, and the `sim` arm's recorder returns `Ok` when no kernel is installed, which would hide it.
#[cfg(all(test, not(feature = "sim")))]
mod production_arm_tests {
    use super::*;

    /// **A queued write that fails is reported by the write that caused it.**
    ///
    /// `tokio::fs::File::write_all` returns `Ok` before the syscall runs, and `File::sync_data`
    /// completes the in-flight write and then **discards its error** (stashing it to surface on the
    /// *next* write). So `write_all` + `sync_data` both answered `Ok` for a record that failed, and
    /// the durability receipt built on that pair claimed `OnDisk` for bytes that never reached disk
    /// — with the error then blaming the following record. Found by the Phase-C adversarial audit.
    ///
    /// A read-only handle makes the queued write fail at the syscall, the same shape as `ENOSPC` on
    /// a full disk and deterministic. Before the fix this returned `Ok`.
    #[tokio::test]
    async fn a_queued_write_that_fails_is_reported_by_the_write_that_caused_it() {
        let dir = std::env::temp_dir().join(format!("sim-seam-queued-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).expect("mkdir");
        let path = dir.join("wal.bin");
        std::fs::write(&path, b"").expect("create");

        let mut read_only = tokio::fs::OpenOptions::new()
            .read(true)
            .open(&path)
            .await
            .expect("open read-only");

        let res = fs_write_all(&mut read_only, "wal.bin", b"a record that cannot be written").await;
        assert!(
            res.is_err(),
            "a write that cannot reach the file must not answer Ok — a durability receipt is built \
             on exactly this answer, and reported OnDisk when it lied"
        );

        let _ = std::fs::remove_dir_all(&dir);
    }
}

#[cfg(all(test, feature = "sim"))]
mod no_kernel_tests {
    /// The `sim` build's seams reported **success for a failed effect** whenever no kernel was
    /// installed: `kernel_fs` answered `Ok(())` before looking at the real outcome, so a write to a
    /// path that is a directory came back `Ok`, a snapshot "succeeded" over an `EISDIR`, and two
    /// durability tests that pass in every other build failed under `--features sim` (CI's
    /// `-p mycelium-core --features sim` step, the adversarial review's follow-up on #584). Without a
    /// kernel a seam is the call it replaced, errors included. Seen failing first: the write to a
    /// directory returned `Ok`.
    #[tokio::test]
    async fn without_a_kernel_a_failed_effect_is_still_a_failure() {
        let dir = std::env::temp_dir().join(format!("myc-seam-nokernel-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(dir.join("is-a-dir")).unwrap();
        assert!(super::installed::mode().is_none(), "no kernel installed on this thread");
        let e = super::fs_write(&dir.join("is-a-dir"), "snapshot.tmp", b"x").await
            .expect_err("writing a directory path fails, kernel or no kernel");
        assert!(e.to_string().to_lowercase().contains("directory"), "the real error, not a stand-in: {e}");
        let e = super::fs_rename(&dir.join("absent"), &dir.join("elsewhere"), "snapshot.bin").await
            .expect_err("renaming a missing file fails");
        assert_eq!(e.kind(), std::io::ErrorKind::NotFound, "the real error's kind survives: {e}");
        let e = super::fs_read(&dir.join("absent"), "wal.bin#tail").await.expect_err("reading a missing file fails");
        assert_eq!(e.kind(), std::io::ErrorKind::NotFound, "{e}");
        let _ = std::fs::remove_dir_all(&dir);
    }
}
