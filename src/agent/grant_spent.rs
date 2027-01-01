//! **The spent-decision memory** (identity-and-lifecycle I7-S, PR 2; #813's review, F1, the replay half): the
//! addressed node's own record of the answers it gave to grant requests — issued, refused, revoked — kept where no
//! member can delete it.
//!
//! Before it, the decision routes knew a request was answered only from `grant/{agent}/{request}/issued`,
//! `…/refused` and the revocation beside them: KV records any admitted member can tombstone. With the answer gone, the same signed
//! decision body was admitted again while its signature was fresh — up to 900 s of node time at the default drift —
//! two `grant.issue` records from one signature. The answer now rests on this memory first:
//!
//! - **The journal** ([`SpentDecisions`], stream `grant/decisions`, `grants/decisions.journal` under `[persistence]`,
//!   never gossiped). An answer is appended and fsynced **before** its KV record is written; a restart folds it back;
//!   a member's KV write cannot touch it. An answer whose KV write then fails is withdrawn in this process, so a retry
//!   can be made — and from the journal only when the write cannot have reached the disk. A crash between the fsync and
//!   the KV write leaves the request answered with no KV record, until the answer's bound.
//! - **The fold in memory**, read under the route's per-request claim (`DecisionClaim`, `http/grants.rs`), with the
//!   signature checked fresh again at that instant: an issue or refusal of a request this node answered is `409
//!   already_answered` **whatever the KV holds** — a refusal the KV did not explain is counted (`answered_off_record`).
//!   A revocation is on the denial side and is never blocked: one the KV lost is written again
//!   (`restated`). **An issue is kept with the grant itself**, so the grant is revoked by what this node issued, not by the
//!   record a member may have removed or written over (#1219).
//! - **The start fence, where it cannot remember** — no journal (no `[persistence]`), a journal that did not exist
//!   before this start (a first start, or one deleted with the WAL kept), or one that held an entry that did not
//!   decode. Such a node cannot know what an earlier process answered, so it refuses every **signed issue** the earlier
//!   process could have admitted: one whose signed time `t` is earlier than this start plus the drift bound ahead (`409
//!   decision_predates_start`, counted `before_start`). A decider re-signs once the fence has passed — at most the drift
//!   bound ahead after the start, 300 s at the default. Refusals and revocations (idempotent, or on the denial side)
//!   are not fenced. A memory whose start was never marked
//!   fences every signed issue.
//! - **The fence lifted for a request this process created** (#1068, PR 1; `deprecations.md` §249). No earlier process
//!   can have answered a request this one created after its start, so a signed issue on it is not fenced — when all
//!   of these hold, and only then: the request id carries **this start's tag** ([`SpentDecisions::start_tag`]: the
//!   start's time and 64 bits from the OS's cryptographic source drawn at the start, so an earlier process can
//!   neither have minted the id nor have had a decider sign for it); this process recorded the request when it minted it ([`SpentDecisions::note_minted`], in
//!   memory only, never the KV — a member's write cannot add an entry); the decision's signed `shown` block names
//!   exactly what was minted (not the KV record, which a member can rewrite); and the decision was signed no earlier
//!   than the mint less the drift bound ahead. Counted `fence_lifted_minted_here`. An unnamed signed decision (admitted
//!   under `gateway_accept_unnamed_decisions`) names nothing to compare and stays fenced. The memory of minted
//!   requests is bounded ([`MINTED_CAP`]): past it, after a prune of the expired, a request is not recorded and stays
//!   fenced (`minted_unrecorded`) — the safe side.
//!
//! **How long an answer is kept** (the row's window: the signature's admission span, bounded further by the signed
//! expiry). Until the latest of: the decision's admission span (`t` plus `CALLER_CONTEXT_MAX_AGE_MS` plus the drift
//! behind, plus one — after it the signature is `stale`); the request's expiry as this node read it (after it an issue
//! or a refusal is `expired`, from the signed block too); and, for an issue or a revocation, the grant's `valid_until`
//! (while the grant stands, a re-issue would lower its revocation checkpoint). The result is capped at
//! [`SpentDecisions::hold_cap_ms`] after the answer — an hour, or the admission span if longer (the request's expiry
//! is a member-writable record's), so the memory holds at most the answers of that last stretch; it is pruned when it has doubled since its last prune, and the journal compacted to
//! what is held then.
//!
//! **Not built, stated:** two gateways answering one request each remember only their own answer (as the claim
//! serialises only one node's decisions); a journal entry corrupted inside a complete frame is skipped and counted, and
//! raises the start fence. A request created on **another** node (an agent on a member, decided at this gateway) is
//! not this process's and stays fenced for the drift bound after this gateway's start, where it cannot remember
//! (#1068).

use crate::mandate::Moment;
use super::grant_decision::Shown;
use super::journal::{Journal, KeepRecord, RewriteOutcome};
use crate::mandate::grant::SignedMandateGrant;
use serde::{Deserialize, Serialize};
use std::collections::HashMap;
use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};
use std::sync::{Arc, Mutex};

/// The journal's stream identity (one per destination).
const STREAM: &str = "grant/decisions";

/// The smallest size at which the memory is pruned.
const PRUNE_FLOOR: u64 = 1_024;

/// The longest an answer is held after it is recorded, at least: the grant window's cap. Every bound an answer is held
/// for is inside it but two — the request's expiry, which the record states and a member can rewrite, and the
/// signature's admission span, which grows with `max_clock_drift_ms` — so the bound is capped at the larger of this and
/// the span ([`SpentDecisions::hold_cap_ms`]), whatever the caller passes (#886's review, finding 5; confirm round,
/// item 5: past about 1 650 s of drift the span exceeds the hour).
pub(crate) const HOLD_CAP_MS: u64 = crate::mandate::grant::GRANT_TTL_CAP_SECS * 1_000;

/// The most requests this process remembers minting (#1068, PR 1): past it, after the expired are pruned, a request is
/// not recorded, and a signed issue on it is fenced as any other (`minted_unrecorded`). A soft bound: concurrent mints
/// at the edge may each pass the check.
pub(crate) const MINTED_CAP: usize = 4_096;

/// A grant request this process minted after its start (#1068, PR 1): when, and what a decision on it must name.
#[derive(Clone, Debug)]
struct Minted {
    at_ms: u64,
    shown: Shown,
}

/// An answer this node gave to a grant request.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub(crate) enum Answer {
    Issued,
    Refused,
    /// A revocation of the grant this node issued: it implies the issue.
    Revoked,
}

impl Answer {
    pub(crate) fn label(self) -> &'static str {
        match self {
            Answer::Issued => "issued",
            Answer::Refused => "refused",
            Answer::Revoked => "revoked",
        }
    }
}

/// One request's answer, as the memory holds it.
#[derive(Clone, Debug)]
struct Held {
    answer: Answer,
    /// What was issued, for an issue and for the revocation after it.
    grant: Option<Arc<SignedMandateGrant>>,
    /// Node time after which nothing this answer guards can be admitted any more.
    until_ms: u64,
    /// When it was given: for a revocation the first time, however often it is made again.
    at_ms: u64,
}

#[derive(Serialize, Deserialize)]
#[serde(tag = "e", rename_all = "lowercase")]
enum Entry {
    /// `key` (`grant/{holder}/{request}`) was answered with `grant`, held until `until_ms`. The whole grant, so that what this node
    /// needs to end it is its own to say, whatever a member did to the grant's record.
    Issued { key: String, grant: Box<SignedMandateGrant>, until_ms: u64, at_ms: u64 },
    /// `key` was refused, or its grant revoked.
    Answered { key: String, answer: Answer, until_ms: u64, at_ms: u64 },
    /// The answer `answer` at `key` was not written to the KV after all: forgotten, so a retry can be made.
    Withdrawn { key: String, answer: Answer, at_ms: u64 },
    /// Answers whose bound was at or before `at_ms` were dropped from this file. The newest of these is kept: it is how a start knows that they had
    /// ended, should the clock have been set back meanwhile.
    Dropped { at_ms: u64 },
}

/// Why the memory refused a decision; each a counter on `GET /stats` (`grant_decision_memory`) and a label of
/// `mycelium_grant_decision_memory_refusals_total{reason}`.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum Refusal {
    /// The memory holds the answer and the KV does not: tombstoned, or not yet arrived — a replay's shape.
    AnsweredOffRecord,
    /// A signed decision an earlier process could have admitted, at a node that cannot remember what it answered.
    BeforeStart,
}

impl Refusal {
    pub(crate) fn label(self) -> &'static str {
        match self {
            Refusal::AnsweredOffRecord => "answered_off_record",
            Refusal::BeforeStart => "before_start",
        }
    }
}

/// This node's record of the answers it gave to grant requests: the journal, and its fold in memory.
#[derive(Default)]
pub(crate) struct SpentDecisions {
    journal: arc_swap::ArcSwapOption<Journal>,
    /// Lock-order row 85: each answered request's newest answer, from the journal. Leaf; never held across an
    /// `await` (the journal append and its compaction are awaited with it released).
    held: Mutex<HashMap<String, Held>>,
    /// The map's size after its last prune, doubled: the next size at which it is pruned.
    prune_at: AtomicU64,
    /// When this process began answering decisions, in node time (`GossipAgent::start`).
    started_ms: AtomicU64,
    /// The signature's whole admission span (behind plus ahead, plus one), set with the start: an answer is held at
    /// least this long whatever the cap.
    span_ms: AtomicU64,
    /// Whether the memory holds every answer an earlier process gave: a journal **that existed before this start** is
    /// open and every entry decoded.
    remembers: AtomicBool,
    /// A draw from the operating system's cryptographic source at this start (`sim_seam::os_random_u64`, recorded as
    /// the `grant/start-tag` input so a replay supplies it): with `started_ms`, this start's tag.
    start_draw: AtomicU64,
    /// Whether this start's draw came from the OS source. When it did not, the tag is guessable and nothing is lifted:
    /// every signed issue is fenced as before (fails closed).
    start_draw_ok: AtomicBool,
    /// The grant requests this process minted since its start, by key (#1068, PR 1): `papaya`, not a lock — every
    /// entry is written once at its mint and removed only when its write failed or it is pruned past its expiry, so no
    /// lock-order row. In memory only; cleared at each start.
    minted: papaya::HashMap<String, Minted>,
    /// Answer records (`…/issued`, `…/refused`) whose write was not established and whose tombstone is not known to be on
    /// disk: each is taken back durably before an answer of the other kind is written (`grants::taken_back`). Read and
    /// written under the route's claim on the request. In memory only: after a restart the log has said which it holds.
    /// Each to the end of the longest time its answer can matter ([`hold_cap_ms`](Self::hold_cap_ms)), pruned with `held`.
    unestablished: papaya::HashMap<String, u64>,
    /// Signed issues the start fence let through because this process minted their request (`/stats`
    /// `grant_decision_memory.fence_lifted_minted_here`).
    pub(crate) fence_lifted_minted_here: AtomicU64,
    /// Requests minted while [`MINTED_CAP`] was reached: not remembered, so fenced as any other.
    pub(crate) minted_unrecorded: AtomicU64,
    pub(crate) answered_off_record: AtomicU64,
    pub(crate) before_start: AtomicU64,
    /// Copies of `…/checkpoint` an issue read and treated as absent: not this node's signature, or another grant's.
    pub(crate) checkpoints_unverified: AtomicU64,
    /// Journal entries that did not decode at open; skipped (each raises the start fence).
    pub(crate) undecoded: AtomicU64,
    /// Compactions of the journal that failed.
    pub(crate) compactions_failed: AtomicU64,
    /// Revocations of a grant this node had revoked, which the KV no longer held: re-stated, never refused
    /// (a revocation is on the denial side; #886's review, D-b).
    pub(crate) restated: AtomicU64,
    /// Records of a revocation written again because a member had written over them or deleted them (`grant_revocations`).
    pub(crate) reasserted: AtomicU64,
    /// Revocations the journal did not take: journaled best-effort, so the revocation's records were written all the
    /// same (#886's confirm round, item 2). `GET /stats` `grant_decision_memory.revocation_journal_failures`.
    pub(crate) revocation_journal_failures: AtomicU64,
    /// Test only: the tick the next request is minted at (`0`: the clock's). See [`SpentDecisions::mint_tick`].
    #[cfg(test)]
    pub(crate) next_mint_for_test: AtomicU64,
}

impl std::fmt::Debug for SpentDecisions {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("SpentDecisions").finish_non_exhaustive()
    }
}

/// Fold one answer into `held`: a revocation outranks the issue it revokes; the bound is the later of the two.
fn merge(held: &mut HashMap<String, Held>, key: String, answer: Answer, until_ms: u64, at_ms: u64, grant: Option<Arc<SignedMandateGrant>>) {
    let e = held.entry(key).or_insert(Held { answer, until_ms, at_ms, grant: None });
    if answer == Answer::Revoked {
        e.at_ms = if e.answer == answer { e.at_ms.min(at_ms) } else { at_ms };
    }
    e.grant = grant.or_else(|| e.grant.take());
    if answer == Answer::Revoked || e.answer != Answer::Revoked {
        e.answer = answer;
    }
    e.until_ms = e.until_ms.max(until_ms);
}

/// Undo one answer in `held`: a withdrawn revocation leaves the issue it would have revoked; a withdrawn issue or
/// refusal leaves nothing. An answer the map does not hold now is left alone.
fn withdraw(held: &mut HashMap<String, Held>, key: &str, answer: Answer) {
    match held.get_mut(key) {
        Some(h) if h.answer == answer && answer == Answer::Revoked => h.answer = Answer::Issued,
        Some(h) if h.answer == answer => {
            held.remove(key);
        }
        _ => {}
    }
}

/// This start's draw for its tag (#1068, PR 1; review round 1, M1): 64 bits from the operating system's cryptographic
/// source — not a replay stream, whose shipped generator is not cryptographic — wrapped in [`sim_seam::input`] so a
/// recording keeps the value and a replay supplies it. `false` when the source failed: the lift is then off for this
/// start (fails closed), and said so.
///
/// [`sim_seam::input`]: mycelium_core::sim_seam::input
fn start_draw() -> (u64, bool) {
    let drawn = mycelium_core::sim_seam::input("grant/start-tag", "os_random_u64", || match mycelium_core::sim_seam::os_random_u64() {
        Ok(v) => format!("{v:016x}"),
        Err(e) => format!("unavailable: {e}"),
    });
    match u64::from_str_radix(&drawn, 16) {
        Ok(v) if drawn.len() == 16 => (v, true),
        _ => {
            tracing::warn!(drawn = %drawn, "grant requests: the start tag's random draw failed; the start fence is not lifted for any request this process mints");
            (0, false)
        }
    }
}

impl SpentDecisions {
    /// Mark this process's start, in node time: the fence's origin. Run by `GossipAgent::start` before any route
    /// serves.
    ///
    /// Also this start's tag (#1068, PR 1): a fresh draw, and the memory of minted requests cleared — a `start()` retried
    /// on the same agent (#1062) lifts nothing an earlier attempt minted.
    pub(crate) fn mark_started(&self, now_ms: u64, span_ms: u64) {
        self.span_ms.store(span_ms, Ordering::Release);
        let (draw, ok) = start_draw();
        self.start_draw.store(draw, Ordering::Release);
        self.start_draw_ok.store(ok, Ordering::Release);
        self.minted.pin().clear();
        self.started_ms.store(now_ms, Ordering::Release);
    }

    /// **This start's tag** (#1068, PR 1), which every grant request id this process mints ends with (`-{tag}`): the
    /// start's node time and 64 bits drawn from the operating system's cryptographic source at the start, in hex. An earlier process could not have minted an id carrying
    /// it — nor a member have written one for an earlier process to answer — so a decision an earlier process admitted
    /// never names a request the fence is lifted for. `0` and a zero draw before any start.
    pub(crate) fn start_tag(&self) -> String {
        format!("{:x}{:016x}", self.started_ms.load(Ordering::Acquire), self.start_draw.load(Ordering::Acquire))
    }

    /// The clock tick the id of a request made **at the gateway's door** (`POST /gateway/grants/request`) begins with; an
    /// agent's own request ticks the clock itself (`state_machine.rs`). A test names it (`next_mint_for_test`, taken once): two processes mint
    /// at one tick only if nothing else writes on the node first, which a test cannot arrange from outside the door.
    #[cfg(feature = "gateway")]
    pub(crate) fn mint_tick(&self, hlc: &mycelium_core::hlc::Hlc) -> u64 {
        #[cfg(test)]
        if let tick @ 1.. = self.next_mint_for_test.swap(0, Ordering::AcqRel) {
            return tick;
        }
        hlc.tick()
    }

    /// Remember that this process minted the grant request at `key` at `at_ms`, a decision on it to name `shown`
    /// (#1068, PR 1). Run by the two mint sites before the request's KV write. Nothing is remembered before a start, for
    /// a mint dated before it, or for an id without this start's tag; past [`MINTED_CAP`] (after a prune of the expired)
    /// nothing either, counted — each stays fenced.
    pub(crate) fn note_minted(&self, key: &str, shown: Shown, at_ms: u64) {
        let started = self.started_ms.load(Ordering::Acquire);
        if started == 0 || at_ms < started || !self.carries_tag(key) {
            return;
        }
        let m = self.minted.pin();
        if m.len() >= MINTED_CAP {
            // Not papaya 0.1.9's `retain`, which dereferences a tagged entry pointer (a misaligned read, an abort under
            // debug assertions): the expired keys collected, then removed.
            let expired: Vec<String> = m.iter().filter(|(_, v)| v.shown.request_expires_at_ms <= at_ms).map(|(k, _)| k.clone()).collect();
            for k in &expired {
                m.remove(k);
            }
        }
        if m.len() >= MINTED_CAP {
            self.minted_unrecorded.fetch_add(1, Ordering::Relaxed);
            tracing::warn!(key, cap = MINTED_CAP, "grant requests: this process remembers {MINTED_CAP} it minted; this one is not remembered, so a signed issue on it is fenced after a start as any other");
            return;
        }
        m.insert(key.to_string(), Minted { at_ms, shown });
    }

    /// Forget a request [`note_minted`](Self::note_minted) remembered: its write failed, so the request this process
    /// minted stands nowhere, and a record a member later writes at the key is not this process's.
    pub(crate) fn forget_minted(&self, key: &str) {
        self.minted.pin().remove(key);
    }

    /// How many minted requests the memory holds now (`/stats`, tests).
    pub(crate) fn minted_len(&self) -> usize {
        self.minted.pin().len()
    }

    /// Whether `key`'s request id (its last segment) ends with `-{this start's tag}`.
    fn carries_tag(&self, key: &str) -> bool {
        key.rsplit('/').next().and_then(|request| request.strip_suffix(self.start_tag().as_str())).is_some_and(|head| head.ends_with('-'))
    }

    /// **Whether the start fence is lifted** for a signed issue at `key` naming `shown`, signed at `t` (#1068, PR 1):
    /// the id carries this start's tag, this process minted it after this start, the block names exactly what was
    /// minted, and `t` is no earlier than the mint less `ahead`. Counted when it is.
    pub(crate) fn lifted_minted_here(&self, key: &str, shown: &Shown, t: u64, ahead: u64) -> bool {
        let started = self.started_ms.load(Ordering::Acquire);
        if started == 0 || !self.start_draw_ok.load(Ordering::Acquire) || !self.carries_tag(key) {
            return false;
        }
        let m = self.minted.pin();
        let lifted = m.get(key).is_some_and(|e| e.at_ms >= started && e.shown.differs_from(shown).is_none() && t >= e.at_ms.saturating_sub(ahead));
        if lifted {
            self.fence_lifted_minted_here.fetch_add(1, Ordering::Relaxed);
        }
        lifted
    }

    /// The longest an answer is held after it is recorded: the larger of [`HOLD_CAP_MS`] and the signature's admission
    /// span.
    pub(crate) fn hold_cap_ms(&self) -> u64 {
        HOLD_CAP_MS.max(self.span_ms.load(Ordering::Acquire))
    }

    /// Fold the journal at `path` and open it for appends. Run once at start, before any route serves. Answers whose
    /// bound has passed are not kept.
    ///
    /// **A journal that does not exist remembers nothing** (#886's review, finding 1): it may have been deleted with
    /// the WAL kept, so the KV comes back with answers this node no longer knows it gave. The memory then remembers
    /// only from this start on, and the start fence stands — so a node's **first** start under `[persistence]` pays one
    /// fence window too. A later start remembers once the journal holds an answer (below).
    ///
    /// **Nor does an empty one** (#1069's review, round 2): a file can exist with no entry in it — created by a start
    /// that was then refused, or by a node that answered nothing — and existence alone is not memory of an earlier
    /// process. A journal remembers only when it existed, held at least one entry, and every entry decoded; otherwise
    /// the start pays one fence window. A node that answered nothing has nothing to remember, so the window costs it
    /// nothing but time; a compaction that left the journal empty (every answer past its bound) pays one too, which is
    /// the safe direction — the fence fails closed.
    pub(crate) fn open_journal(&self, path: &std::path::Path, now_ms: u64) -> std::io::Result<()> {
        let existed = path.exists();
        let existing = if existed { super::journal::read_journal(path)? } else { Vec::new() };
        let mut had_entries = false;
        let mut undecoded = 0;
        {
            let mut held = self.held.lock().unwrap_or_else(|e| e.into_inner());
            for bytes in existing {
                let entry = super::grant_journals::decode::<Entry>(&bytes);
                had_entries |= !matches!(entry, Some(Entry::Dropped { .. }));
                match entry {
                    Some(Entry::Dropped { .. }) => {}
                    Some(Entry::Issued { key, grant, until_ms, at_ms }) => merge(&mut held, key, Answer::Issued, until_ms.min(at_ms.saturating_add(self.hold_cap_ms())), at_ms, Some(Arc::from(grant))),
                    Some(Entry::Answered { key, answer, until_ms, at_ms }) if answer != Answer::Issued => merge(&mut held, key, answer, until_ms.min(at_ms.saturating_add(self.hold_cap_ms())), at_ms, None),
                    Some(Entry::Withdrawn { key, answer, .. }) => withdraw(&mut held, &key, answer),
                    // An issue says what was issued: one that does not is no entry of this form.
                    Some(Entry::Answered { .. }) | None => {
                        undecoded += 1;
                        tracing::warn!(journal = %path.display(), "grant-decision journal: an entry did not decode; skipped — the start fence stands for this process");
                    }
                }
            }
            held.retain(|_, h| h.until_ms > now_ms);
            self.prune_at.store((held.len() as u64).saturating_mul(2).max(PRUNE_FLOOR), Ordering::Relaxed);
        }
        self.undecoded.fetch_add(undecoded, Ordering::Relaxed);
        self.journal.store(Some(Journal::open(path, STREAM)?));
        self.remembers.store(existed && had_entries && undecoded == 0, Ordering::Release);
        Ok(())
    }

    /// Test seam: write, at `path`, the journal of a node that ran before and answered once, long ago — one entry,
    /// past its bound — so a start over it remembers (it existed, held an entry, every entry decoded) and holds nothing.
    /// The test fleets seed it for a node that is to start as one that ran before (#1069's review, round 2: an empty
    /// file no longer stands for that).
    #[cfg(all(test, feature = "compliance"))]
    pub(crate) fn seed_ran_before_for_test(path: &std::path::Path) {
        let entry = super::grant_journals::encode(&Entry::Answered { key: "grant/seed/ran-before".into(), answer: Answer::Refused, until_ms: 0, at_ms: 0 }).unwrap();
        std::fs::write(path, super::journal::frame(&entry).unwrap()).unwrap();
    }

    /// Test seam: what a node that does not remember its answer at `key` goes by (no `[persistence]`, and a restart).
    #[cfg(all(test, feature = "compliance"))]
    pub(crate) fn forget_for_test(&self, key: &str) {
        self.held.lock().unwrap().remove(key);
    }

    /// Test seam: a journal whose writer accepts nothing, so every append ends `DeliveryUnknown` (its one caller,
    /// `grant_spent_tests.rs`, is under `compliance`).
    #[cfg(all(test, feature = "compliance"))]
    pub(crate) fn stall_journal_for_test(&self) {
        self.journal.store(Some(Journal::stalled(STREAM)));
    }

    /// The journal, while it is open.
    #[cfg(feature = "compliance")]
    pub(crate) fn journal(&self) -> Option<std::sync::Arc<Journal>> {
        self.journal.load_full()
    }

    /// Release the journal (shutdown, or a refused start): its ownership lock goes with the last handle — returned, so
    /// a caller can wait for an append still holding one to finish (#1069).
    pub(crate) fn close_journal(&self) -> Option<std::sync::Arc<Journal>> {
        let j = self.journal.swap(None);
        self.remembers.store(false, Ordering::Release);
        j
    }

    /// Whether this node remembers every answer an earlier process gave (a journal that existed is open, every entry
    /// decoded).
    pub(crate) fn remembers(&self) -> bool {
        self.remembers.load(Ordering::Acquire)
    }

    /// The answer this node gave at `key`, if it still holds one at `now_ms`.
    pub(crate) fn held(&self, key: &str, now_ms: u64) -> Option<Answer> {
        self.held.lock().unwrap_or_else(|e| e.into_inner()).get(key).filter(|h| h.until_ms > now_ms).map(|h| h.answer)
    }

    /// The grants this node has revoked and still holds the answer of, those that stand, and when it revoked each.
    pub(crate) fn revoked(&self, now_ms: u64) -> std::collections::BTreeMap<String, u64> {
        let held = self.held.lock().unwrap_or_else(|e| e.into_inner());
        held.iter().filter(|(_, h)| h.answer == Answer::Revoked && h.until_ms > now_ms).map(|(k, h)| (k.clone(), h.at_ms)).collect()
    }

    /// Hold the revocation made at `at_ms`, which the journal does not have, in this process: it is re-asserted all the same.
    pub(crate) fn hold_revoked(&self, key: &str, until_ms: u64, at_ms: u64, now_ms: u64) {
        let until_ms = until_ms.min(now_ms.saturating_add(self.hold_cap_ms()));
        merge(&mut self.held.lock().unwrap_or_else(|e| e.into_inner()), key.to_string(), Answer::Revoked, until_ms, at_ms, None);
    }

    /// The grant this node issued at `key`, revoked since or not, while it holds the answer.
    pub(crate) fn issued(&self, key: &str, now_ms: u64) -> Option<Arc<SignedMandateGrant>> {
        self.held.lock().unwrap_or_else(|e| e.into_inner()).get(key).filter(|h| h.until_ms > now_ms).and_then(|h| h.grant.clone())
    }

    /// The keys of the grants this node issued for requests with the id `request`, while it holds the answers.
    pub(crate) fn issued_for(&self, request: &str, now_ms: u64) -> Vec<String> {
        let held = self.held.lock().unwrap_or_else(|e| e.into_inner());
        held.iter().filter(|(k, h)| h.until_ms > now_ms && h.grant.is_some() && k.rsplit('/').next() == Some(request)).map(|(k, _)| k.clone()).collect()
    }

    /// How many answers the memory holds now (`/stats`, tests).
    pub(crate) fn len(&self) -> usize {
        self.held.lock().unwrap_or_else(|e| e.into_inner()).len()
    }

    /// **The start fence:** `Some(from)` when a decision signed at `t` could have been admitted by an earlier process
    /// and this node cannot remember what that process answered — `from` the earliest signed time admitted. `ahead` is
    /// how far ahead of this node's clock a signed time is admitted (`client_issue_time_window`).
    ///
    /// **A memory whose start was never marked fences everything** (`from` = `u64::MAX`): a door that reaches it
    /// without `GossipAgent::start` cannot reopen the replay by omission.
    pub(crate) fn fenced(&self, t: u64, ahead: u64) -> Option<u64> {
        if self.remembers() {
            return None;
        }
        let started = self.started_ms.load(Ordering::Acquire);
        if started == 0 {
            return Some(u64::MAX);
        }
        let from = started.saturating_add(ahead);
        (t < from).then_some(from)
    }

    /// Count one refusal.
    pub(crate) fn count(&self, why: Refusal) {
        match why {
            Refusal::AnsweredOffRecord => &self.answered_off_record,
            Refusal::BeforeStart => &self.before_start,
        }
        .fetch_add(1, Ordering::Relaxed);
        tracing::debug!(reason = why.label(), "grant-decision memory: a decision refused");
        #[cfg(feature = "metrics")]
        metrics::counter!("mycelium_grant_decision_memory_refusals_total", "reason" => why.label()).increment(1);
    }

    async fn append(&self, entry: &Entry) -> Result<(), String> {
        let Some(j) = self.journal.load_full() else { return Ok(()) };
        let bytes = super::grant_journals::encode(entry)?;
        j.append(bytes).await.map(|_| ()).map_err(|e| e.to_string())
    }

    /// Record that this node answers `key` with `answer`, held until `until_ms`: **on disk, fsynced, before this
    /// returns** on a node with a journal, then in memory. `Err` names why it is not on disk; nothing is remembered
    /// then, and the caller writes no answer. Run under the route's claim on `key`, before the answer's KV write.
    ///
    /// For a refusal or a revocation; an issue says what it issued ([`record_issue`](Self::record_issue)).
    pub(crate) async fn record(&self, key: &str, answer: Answer, until_ms: u64, now: impl Into<Moment>) -> Result<(), String> {
        let now = now.into();
        debug_assert_ne!(answer, Answer::Issued);
        let until_ms = until_ms.min(now.ended_ms.saturating_add(self.hold_cap_ms()));
        self.keep(Entry::Answered { key: key.to_string(), answer, until_ms, at_ms: now.wall_ms }, (key, answer, until_ms, None), now).await
    }

    /// [`record`](Self::record), for the issue of `grant` at `key`.
    pub(crate) async fn record_issue(&self, key: &str, grant: &SignedMandateGrant, until_ms: u64, now: impl Into<Moment>) -> Result<(), String> {
        let now = now.into();
        let until_ms = until_ms.min(now.ended_ms.saturating_add(self.hold_cap_ms()));
        let entry = Entry::Issued { key: key.to_string(), grant: Box::new(grant.clone()), until_ms, at_ms: now.wall_ms };
        self.keep(entry, (key, Answer::Issued, until_ms, Some(Arc::new(grant.clone()))), now).await
    }

    async fn keep(&self, entry: Entry, (key, answer, until_ms, grant): (&str, Answer, u64, Option<Arc<SignedMandateGrant>>), now: Moment) -> Result<(), String> {
        self.append(&entry).await?;
        let pruned = {
            let mut held = self.held.lock().unwrap_or_else(|e| e.into_inner());
            merge(&mut held, key.to_string(), answer, until_ms, now.wall_ms, grant);
            let kept = |held: &HashMap<String, Held>| (held.len() + self.unestablished.len()) as u64;
            let due = kept(&held) >= self.prune_at.load(Ordering::Relaxed).max(PRUNE_FLOOR);
            if due {
                held.retain(|_, h| h.until_ms > now.forget_ms);
                // A key past its bound names a request that has expired too, so none is noted again between the two steps.
                let late = self.unestablished.pin();
                let past: Vec<String> = late.iter().filter(|(_, until_ms)| **until_ms <= now.forget_ms).map(|(k, _)| k.clone()).collect();
                past.iter().for_each(|k| { late.remove(k); });
                self.prune_at.store(kept(&held).saturating_mul(2).max(PRUNE_FLOOR), Ordering::Relaxed);
            }
            due
        };
        if pruned {
            self.compact(now.forget_ms).await;
        }
        Ok(())
    }

    /// Forget the answer `answer` at `key`: its KV write failed, so no answer stands in this process and a retry must
    /// be admitted. In memory always. **Journaled only when `absent`** — the write is known never to reach the disk (the
    /// store refused it, or it was never attempted): a write whose durability was not established may still be in the
    /// WAL and come back at a restart (`ReceiptError::DurabilityNotEstablished`), so its answer stays on the journal and
    /// a restart remembers it (#886's review, finding 3). A journal that does not take the withdrawal leaves the answer
    /// on disk too — the safe side.
    pub(crate) async fn withdraw(&self, key: &str, answer: Answer, now_ms: u64, absent: bool) {
        withdraw(&mut self.held.lock().unwrap_or_else(|e| e.into_inner()), key, answer);
        if !absent {
            return;
        }
        if let Err(e) = self.append(&Entry::Withdrawn { key: key.to_string(), answer, at_ms: now_ms }).await {
            tracing::warn!(key, error = %e, "grant-decision journal: a withdrawal was not journaled; after a restart this answer is remembered though its record was not written");
        }
    }

    /// The record at `key` was not established and is to be taken back before an answer of the other kind.
    pub(crate) fn note_unestablished(&self, key: String, now_ms: u64) {
        self.unestablished.pin().insert(key, now_ms.saturating_add(self.hold_cap_ms()));
    }

    /// Whether the record at `key` is still to be taken back.
    pub(crate) fn is_unestablished(&self, key: &str) -> bool {
        self.unestablished.pin().contains_key(key)
    }

    /// The record at `key` is gone from this node's disk.
    pub(crate) fn note_taken_back(&self, key: &str) {
        self.unestablished.pin().remove(key);
    }

    /// Rewrite the journal to the answers still held at `now_ms`: each entry carries its own bound, so the rewrite
    /// needs nothing else. A failure before the rename leaves the journal as it was. One after it poisons the writer
    /// (`Failed`, as is a writer an earlier failure already poisoned): every later append is refused until a restart
    /// reopens the journal, so a new refusal or issue at the grant-decision door answers `503 not_durable` (a re-ask
    /// of a key this node holds an answer for is answered `already_answered` first) — the safe side — while a revocation is still written, its journal failure counted (`revocation_journal_failures`) and a
    /// withdrawal not journaled. A full queue (`Saturated`) attempted nothing and poisons nothing; a gone writer
    /// (`Closed`) attempted nothing and refuses every later append as a poisoned one does. A lost answer
    /// (`DeliveryUnknown`) leaves the rewrite's fate unknown: it may have finished, or failed either side of the rename.
    async fn compact(&self, now_ms: u64) {
        let Some(j) = self.journal.load_full() else { return };
        // On disk before anything goes: a crash in between leaves one line more than is needed.
        if let Err(e) = self.append(&Entry::Dropped { at_ms: now_ms }).await {
            self.compactions_failed.fetch_add(1, Ordering::Relaxed);
            tracing::warn!(error = %e, "grant-decision journal: not compacted, for it did not take the time by which answers would be dropped");
            return;
        }
        let cap = self.hold_cap_ms();
        let keep: KeepRecord = Box::new(move |bytes: &[u8]| match super::grant_journals::decode::<Entry>(bytes) {
            Some(Entry::Answered { until_ms, .. } | Entry::Issued { until_ms, .. }) => until_ms > now_ms,
            // A withdrawal is kept while an answer it undoes may be: it is no larger than the answer it names.
            Some(Entry::Withdrawn { at_ms, .. }) => at_ms.saturating_add(2 * cap) > now_ms,
            Some(Entry::Dropped { at_ms }) => at_ms >= now_ms,
            // An entry that does not decode is kept: it raises the fence at every start until it is understood.
            None => true,
        });
        match j.rewrite(keep).await {
            Ok(RewriteOutcome::Done(_)) => {}
            Ok(RewriteOutcome::Unchanged(why)) => {
                self.compactions_failed.fetch_add(1, Ordering::Relaxed);
                tracing::warn!(error = %why, "grant-decision journal: a compaction failed before its rename; the journal is as it was");
            }
            Err(e) => {
                self.compactions_failed.fetch_add(1, Ordering::Relaxed);
                // Each answer says only what is known: `Failed` is a poisoned writer (this rewrite failed after its
                // rename, or an earlier failure had poisoned it); `DeliveryUnknown` is the rewrite past the journal's
                // `ACK_TIMEOUT`, its fate unknown; `Saturated` and `Closed` attempted nothing.
                let what = match &e {
                    super::journal::JournalError::Failed(_) => "a compaction failed after its rename, or the writer had \
                        already failed: the writer is poisoned, so a new grant refusal or issue answers 503 not_durable until \
                        a restart (a revocation is still written, its journal failure counted)",
                    super::journal::JournalError::DeliveryUnknown => "a compaction's answer was lost: it may have finished, \
                        or failed before or after its rename; if it poisoned the writer, a new grant refusal or issue answers \
                        503 not_durable until a restart",
                    super::journal::JournalError::Saturated => "a compaction was not queued (the journal's queue is full); \
                        the journal is as it was",
                    super::journal::JournalError::Closed => "a compaction was not attempted: the journal's writer is gone, \
                        so a new grant refusal or issue answers 503 not_durable until a restart",
                };
                tracing::warn!(error = %e, "grant-decision journal: {what}");
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn a_grant() -> SignedMandateGrant {
        let key = ed25519_dalek::SigningKey::from_bytes(&[7; 32]);
        let id = |s: &str| crate::mandate::PrincipalId::new(s).unwrap();
        let mandate = crate::mandate::Mandate {
            holder: id("token:fleet/forecaster"), established_by: id("node:127.0.0.1:1"), purpose: "a test's".into(), scope: "grant:r1".into(),
            operations: vec!["tools/call:tool:t".into()], epoch: 1, term: crate::mandate::TermId::new("r1").unwrap(), valid_from_ms: 1, valid_until_ms: u64::MAX,
        };
        crate::mandate::test_sign::grant(&key, mandate, mycelium_core::sig::FleetId::from_bytes([1; 32]).unwrap())
    }

    /// **The journal says what was issued, over a restart** (#1219): the whole grant, also once it is revoked, and to a request's id. An
    /// issue that says nothing of its grant is no entry of this form, and raises the fence as any such does.
    #[tokio::test]
    async fn an_issue_is_remembered_with_its_grant() {
        let dir = scratch("issued");
        let path = dir.join("decisions.journal");
        let m = SpentDecisions::default();
        m.open_journal(&path, 1_000).unwrap();
        m.record_issue("grant/a/r1", &a_grant(), 5_000, 1_000).await.unwrap();
        m.record("grant/a/r1", Answer::Revoked, 4_000, 1_500).await.unwrap();
        m.record("grant/a/r2", Answer::Refused, 5_000, 1_500).await.unwrap();
        drop(m.close_journal());
        drop(m);
        let again = SpentDecisions::default();
        again.open_journal(&path, 2_000).unwrap();
        assert_eq!((again.held("grant/a/r1", 2_000), again.issued("grant/a/r1", 2_000).as_deref()), (Some(Answer::Revoked), Some(&a_grant())));
        assert_eq!((again.issued_for("r1", 2_000), again.issued_for("r2", 2_000), again.issued_for("r1", 5_000)), (vec!["grant/a/r1".to_string()], vec![], vec![]));
        assert!(again.remembers());
        again.append(&Entry::Answered { key: "grant/a/r3".into(), answer: Answer::Issued, until_ms: 9_000, at_ms: 2_000 }).await.unwrap();
        drop(again.close_journal());
        let odd = SpentDecisions::default();
        odd.open_journal(&path, 2_000).unwrap();
        assert_eq!((odd.held("grant/a/r3", 2_000), odd.remembers()), (None, false));
        let _ = std::fs::remove_dir_all(&dir);
    }

    fn scratch(tag: &str) -> std::path::PathBuf {
        let dir = std::env::temp_dir().join(format!("i7s-spent-{tag}-{}", crate::test_util::alloc_port()));
        let _ = std::fs::remove_dir_all(&dir);
        dir
    }

    /// **What the journal dropped has ended, also for a start whose clock was set back since.** And a moment by a clock that is a day ahead drops
    /// nothing, and its entry does not hide the right ones from the start. Seen failing with the memory pruned by the time that decides ends, and
    /// with a start that takes the newest time however far ahead. That the line is there when no entry is: the next test.
    #[tokio::test]
    async fn what_the_journal_dropped_does_not_come_back_with_an_earlier_clock() {
        use mycelium_core::decision_clock::DecisionClock;
        const T: u64 = 1_800_000_000_000;
        let (dir, answers) = (scratch("dropped"), PRUNE_FLOOR - 1);
        let path = dir.join("grants").join("decisions.journal");
        let clock = DecisionClock::new(T);
        let m = SpentDecisions::default();
        m.open_journal(&path, T).unwrap();
        for i in 0..answers {
            m.record(&format!("grant/a/r{i}"), Answer::Revoked, T + 60_000, clock.at(T)).await.unwrap();
        }
        m.record("grant/a/a-day-ahead", Answer::Refused, T + 2 * 86_400_000, clock.at(T + 86_400_000)).await.unwrap();
        let kept = m.len() as u64;
        // An hour on, they have ended and go, with as many more.
        let later = T + 3_600_000;
        for i in 0..2 * answers {
            m.record(&format!("grant/a/s{i}"), Answer::Refused, later + 60_000, clock.at(later)).await.unwrap();
        }
        m.close_journal();
        let first_gone = m.held("grant/a/r0", T).is_none();
        let says = super::super::grant_journals::readings(&path);
        let again = DecisionClock::new(T + 1);
        again.was(says);
        let (now, reopened) = (again.at(T + 1), SpentDecisions::default());
        reopened.open_journal(&path, now.forget_ms).unwrap();
        reopened.close_journal();
        let _ = std::fs::remove_dir_all(&dir);
        assert_eq!(kept, answers + 1, "a moment a day ahead dropped answers");
        assert!(first_gone, "the premise: they were dropped an hour later");
        assert_eq!((now.ended_ms, now.wall_ms), (later, T + 1), "the grants whose revocations were dropped count as ended");
    }

    /// The line alone is enough: a file from which everything went still says by when, and is not taken for a memory of answers. Seen failing without
    /// the line.
    #[tokio::test]
    async fn an_emptied_journal_says_by_when_and_remembers_nothing() {
        let dir = scratch("emptied");
        let path = dir.join("grants").join("decisions.journal");
        let m = SpentDecisions::default();
        m.open_journal(&path, 1_000).unwrap();
        m.record("grant/a/r1", Answer::Refused, 2_000, 1_000).await.unwrap();
        m.compact(5_000).await;
        m.compact(6_000).await;
        m.close_journal();
        let (says, lines) = (super::super::grant_journals::readings(&path), super::super::journal::read_journal(&path).unwrap().len());
        let reopened = SpentDecisions::default();
        reopened.open_journal(&path, 6_000).unwrap();
        let remembers = reopened.remembers();
        reopened.close_journal();
        let _ = std::fs::remove_dir_all(&dir);
        assert_eq!((says, lines, remembers), (vec![6_000], 1, false));
    }

    /// **Records still to be taken back count towards the prune and go by it**, as answers do: a disk that fails every write
    /// leaves only these.
    #[tokio::test]
    async fn records_to_take_back_are_pruned_with_the_answers() {
        let m = SpentDecisions::default();
        for i in 0..1_100 {
            m.note_unestablished(format!("grant/a/late{i}/issued"), 1_000);
        }
        let past = 1_000 + m.hold_cap_ms();
        m.note_unestablished("grant/a/still/issued".into(), past);
        assert!(m.is_unestablished("grant/a/late0/issued"));
        m.record("grant/a/later", Answer::Refused, past + 1, past).await.unwrap();
        assert_eq!((m.unestablished.len(), m.is_unestablished("grant/a/still/issued")), (1, true), "BOUNDED: kept past the time their answers can matter");
    }

    /// **The memory is bounded and pruned past its window** (I7-S, PR 2). An answer is held until its bound and not
    /// after; a revocation outranks its issue and keeps the later bound; a withdrawn revocation leaves the issue. Past
    /// the doubling threshold the memory is pruned to what is held, and the journal compacted to the same: a reopen
    /// folds only the answers still held, and the file holds no more entries than that. Seen failing first with the
    /// prune's `retain` removed (the memory and the file kept every expired answer). An answer's bound is capped at
    /// `HOLD_CAP_MS` after it is recorded, whatever the caller passes (#886's review, finding 5) — seen failing with
    /// the cap removed.
    #[tokio::test]
    async fn the_memory_is_bounded_and_pruned_past_its_window() {
        let dir = scratch("prune");
        let path = dir.join("grants").join("decisions.journal");
        let m = SpentDecisions::default();
        m.open_journal(&path, 1_000).unwrap();
        assert!(!m.remembers(), "a journal that did not exist remembers nothing of an earlier process");
        m.record_issue("grant/a/r1", &a_grant(), 5_000, 1_000).await.unwrap();
        assert_eq!(m.held("grant/a/r1", 4_999), Some(Answer::Issued));
        assert_eq!(m.held("grant/a/r1", 5_000), None, "BOUNDED: not held at its bound");
        m.record("grant/a/far", Answer::Refused, u64::MAX, 1_000).await.unwrap();
        assert_eq!((m.held("grant/a/far", HOLD_CAP_MS), m.held("grant/a/far", 1_000 + HOLD_CAP_MS)), (Some(Answer::Refused), None), "CAPPED");
        m.withdraw("grant/a/far", Answer::Refused, 1_000, true).await;
        // A drift bound past ~1 650 s makes the admission span longer than the hour: the cap is the span then.
        let wide = SpentDecisions::default();
        let span = 2 * HOLD_CAP_MS;
        wide.mark_started(1_000, span);
        wide.record_issue("grant/a/wide", &a_grant(), 1_000 + span, 1_000).await.unwrap();
        assert_eq!((wide.hold_cap_ms(), wide.held("grant/a/wide", 1_000 + HOLD_CAP_MS)), (span, Some(Answer::Issued)), "CAP: never below the admission span");
        m.record("grant/a/r1", Answer::Revoked, 3_000, 1_000).await.unwrap();
        assert_eq!(m.held("grant/a/r1", 4_999), Some(Answer::Revoked), "a revocation outranks the issue, the later bound kept");
        m.withdraw("grant/a/r1", Answer::Revoked, 1_000, true).await;
        assert_eq!(m.held("grant/a/r1", 4_999), Some(Answer::Issued), "a withdrawn revocation leaves the issue");
        m.withdraw("grant/a/r1", Answer::Issued, 1_000, true).await;
        assert_eq!(m.held("grant/a/r1", 1_000), None, "a withdrawn issue leaves nothing");

        // 1 100 answers held until 10 000 and one held for an hour; recorded past the first's bound, the prune keeps
        // the hour's only and the journal is compacted.
        for i in 0..1_100 {
            m.record(&format!("grant/a/old{i}"), Answer::Refused, 10_000, 2_000).await.unwrap();
        }
        assert!(m.len() >= 1_024, "{}", m.len());
        m.record_issue("grant/a/kept", &a_grant(), 3_600_000, 20_000).await.unwrap();
        // The prune ran at the 1 024th: entries recorded after it are pruned at the next doubling. Push past it.
        let mut n = 0;
        while m.len() > 1 && n < 4_096 {
            m.record(&format!("grant/a/late{n}"), Answer::Refused, 15_000, 20_000).await.unwrap();
            n += 1;
        }
        assert_eq!(m.len(), 1, "PRUNED: only the answer still held");
        assert_eq!(m.held("grant/a/kept", 20_000), Some(Answer::Issued));
        m.close_journal();
        let on_disk = super::super::journal::read_journal(&path).unwrap();
        let reopened = SpentDecisions::default();
        reopened.open_journal(&path, 20_000).unwrap();
        let remembers = reopened.remembers();
        reopened.close_journal();
        let _ = std::fs::remove_dir_all(&dir);
        assert_eq!(reopened.len(), 1, "a reopen folds only what is held");
        assert!(remembers, "a journal that existed remembers");
        assert!(on_disk.len() < 64, "COMPACTED: the journal holds {} entries", on_disk.len());
    }

    /// **The start fence** (I7-S, PR 2): with no journal, a decision signed before this start plus the drift bound
    /// ahead is fenced, and one signed at or after it is not; a memory whose start was never marked fences everything
    /// (#886's review, D-a); a journal that did not exist before this start remembers nothing (#886's review, finding
    /// 1), one that did, every entry of which decoded, fences nothing; with an entry that did not decode, the fence
    /// stands. Seen failing first with `fenced` returning `None`, and with the unmarked and the not-existed cases planted
    /// out.
    #[tokio::test]
    async fn the_start_fence_stands_only_where_the_memory_cannot_remember() {
        let m = SpentDecisions::default();
        assert_eq!(m.fenced(u64::MAX - 1, 300_000), Some(u64::MAX), "UNMARKED: a memory never started fences everything");
        m.mark_started(100_000, 0);
        assert_eq!(m.fenced(399_999, 300_000), Some(400_000), "FENCED: an earlier process could have admitted it");
        assert_eq!(m.fenced(400_000, 300_000), None, "signed after the fence");
        let dir = scratch("fence");
        let path = dir.join("decisions.journal");
        let j = SpentDecisions::default();
        j.mark_started(100_000, 0);
        j.open_journal(&path, 100_000).unwrap();
        assert_eq!(j.fenced(1, 300_000), Some(400_000), "NOT EXISTED: a journal created now remembers no earlier process");
        j.close_journal();
        drop(j);
        // #1069's review, round 2: the file exists now, empty — a refused start's, or a node's that answered nothing.
        let empty = SpentDecisions::default();
        empty.mark_started(100_000, 0);
        empty.open_journal(&path, 100_000).unwrap();
        assert_eq!(empty.fenced(1, 300_000), Some(400_000), "EMPTY: a journal with no entry remembers no earlier process");
        empty.record_issue("grant/a/answered", &a_grant(), u64::MAX / 2, 100_000).await.unwrap();
        empty.close_journal();
        drop(empty);
        let e = SpentDecisions::default();
        e.mark_started(100_000, 0);
        e.open_journal(&path, 100_000).unwrap();
        assert_eq!(e.fenced(1, 300_000), None, "a journal that existed remembers");
        e.close_journal();
        drop(e);
        // A frame that is not an entry.
        let raw = Journal::open(&path, STREAM).unwrap();
        raw.append(b"not an entry".to_vec()).await.unwrap();
        drop(raw);
        let k = SpentDecisions::default();
        k.mark_started(100_000, 0);
        k.open_journal(&path, 100_000).unwrap();
        let fenced = k.fenced(1, 300_000);
        k.close_journal();
        let _ = std::fs::remove_dir_all(&dir);
        assert_eq!((fenced, k.undecoded.load(Ordering::Relaxed)), (Some(400_000), 1), "an undecoded entry raises the fence");
    }

    /// **Two starts at the same instant draw different tags** (#1068, PR 1; review round 1, M1): the tag's draw is the
    /// OS source's, so an earlier process cannot reproduce a later start's tag from its time. Seen failing first with
    /// the draw planted to 0 (the two tags were equal).
    #[test]
    fn two_starts_at_the_same_instant_draw_different_tags() {
        let (a, b) = (SpentDecisions::default(), SpentDecisions::default());
        a.mark_started(100_000, 0);
        b.mark_started(100_000, 0);
        assert_ne!(a.start_tag(), b.start_tag(), "TAG: two starts at one instant share a tag");
        assert!(a.start_draw_ok.load(Ordering::Relaxed) && b.start_draw_ok.load(Ordering::Relaxed), "the OS source answered");
    }

    /// **A start whose draw failed lifts nothing** (#1068, PR 1; review round 2): with the OS source unavailable the
    /// tag is guessable, so a request minted under it, named exactly, stays fenced. Seen failing first with the
    /// `start_draw_ok` check removed from `lifted_minted_here` (the request was lifted).
    #[test]
    fn a_start_whose_draw_failed_lifts_nothing() {
        let shown = Shown::new("t", "tool:t@n", "00", 9_000_000);
        let m = SpentDecisions::default();
        m.mark_started(100_000, 0);
        m.start_draw_ok.store(false, Ordering::Release);
        let key = format!("grant/a/01-{}", m.start_tag());
        m.note_minted(&key, shown.clone(), 100_000);
        assert!(!m.lifted_minted_here(&key, &shown, 100_000, 300_000), "FAIL CLOSED: a start whose draw failed lifted the fence");
        assert_eq!(m.fence_lifted_minted_here.load(Ordering::Relaxed), 0);
    }

    /// **The fence is lifted only for a request this start minted** (#1068, PR 1), at the memory: a mint before any
    /// start, dated before this start, or under an id without this start's tag is not remembered; a remembered one is
    /// lifted for exactly its block and a signature no earlier than the mint less `ahead`; a retried start draws a new
    /// tag and forgets what the earlier attempt minted; a failed write is forgotten; past the cap the expired are pruned,
    /// and past it still nothing is remembered, counted. Seen failing first, one build per plant: the tag check removed
    /// (the untagged and the earlier-start ids were lifted); the `t` bound removed; the clear at `mark_started` removed;
    /// the prune removed (the cap counted a request while the memory held only expired ones).
    #[test]
    fn the_fence_is_lifted_only_for_a_request_this_start_minted() {
        let shown = |exp: u64| Shown::new("t", "tool:t@n", "00", exp);
        let m = SpentDecisions::default();
        let key = |m: &SpentDecisions, id: &str| format!("grant/a/{id}-{}", m.start_tag());
        let early = key(&m, "01");
        m.note_minted(&early, shown(9_000_000), 50_000);
        m.mark_started(100_000, 0);
        let first_tag = m.start_tag();
        assert!(!m.lifted_minted_here(&early, &shown(9_000_000), 100_000, 300_000), "UNSTARTED: a mint before any start is not remembered");
        let before = key(&m, "02");
        m.note_minted(&before, shown(9_000_000), 99_999);
        assert!(!m.lifted_minted_here(&before, &shown(9_000_000), 100_000, 300_000), "BEFORE: a mint dated before this start");
        m.note_minted("grant/a/03", shown(9_000_000), 100_000);
        assert!(!m.lifted_minted_here("grant/a/03", &shown(9_000_000), 100_000, 300_000), "UNTAGGED: an id without this start's tag");
        let k = key(&m, "04");
        m.note_minted(&k, shown(9_000_000), 500_000);
        assert!(!m.lifted_minted_here(&k, &shown(9_000_001), 500_000, 300_000), "BLOCK: another block than the one minted");
        assert!(!m.lifted_minted_here(&k, &shown(9_000_000), 199_999, 300_000), "EARLY: signed before the mint less ahead");
        assert!(m.lifted_minted_here(&k, &shown(9_000_000), 200_000, 300_000), "LIFTED");
        assert_eq!(m.fence_lifted_minted_here.load(Ordering::Relaxed), 1, "counted once");
        let failed = key(&m, "05");
        m.note_minted(&failed, shown(9_000_000), 500_000);
        m.forget_minted(&failed);
        assert!(!m.lifted_minted_here(&failed, &shown(9_000_000), 500_000, 300_000), "FORGOTTEN: a request whose write failed");

        // A retried start on the same agent: a new tag, and nothing the earlier attempt minted is lifted.
        m.mark_started(600_000, 0);
        assert_ne!(m.start_tag(), first_tag, "a new start, a new tag");
        assert!(!m.lifted_minted_here(&k, &shown(9_000_000), 600_000, 300_000), "RETRIED: the earlier attempt's mint");
        assert_eq!(m.minted_len(), 0, "cleared at the start");

        // The bound: expired entries pruned first; past the cap with none expired, not remembered and counted.
        for i in 0..MINTED_CAP {
            m.note_minted(&key(&m, &format!("x{i}")), shown(700_000), 600_000);
        }
        let late = key(&m, "late");
        m.note_minted(&late, shown(9_000_000), 800_000);
        assert_eq!((m.minted_len(), m.minted_unrecorded.load(Ordering::Relaxed)), (1, 0), "PRUNED: the expired made room");
        for i in 0..MINTED_CAP - 1 {
            m.note_minted(&key(&m, &format!("y{i}")), shown(9_000_000), 800_000);
        }
        let over = key(&m, "over");
        m.note_minted(&over, shown(9_000_000), 800_000);
        assert_eq!(m.minted_unrecorded.load(Ordering::Relaxed), 1, "CAPPED: counted");
        assert!(!m.lifted_minted_here(&over, &shown(9_000_000), 800_000, 300_000), "CAPPED: fenced as any other");
    }
}
