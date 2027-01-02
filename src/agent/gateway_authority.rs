//! **Mandates established at the gateway** (Boundary H item A1, gateway wiring) —
//! [`docs/design/authority-at-execution.md`](../../../docs/design/authority-at-execution.md) §6.
//!
//! # The gap this closes
//!
//! AE1 gave the action envelope a slot for the enforcement point's finding about a mandate, and the
//! gateway always filled it with `None`: it held nothing it could verify. So a policy rule that
//! **requires** a mandate could never be satisfied at the gateway — it always answered
//! `Indeterminate`. With P2's portable grants and A1's execution gate, the gateway can now
//! **establish** a mandate for the call in front of it.
//!
//! # What a caller presents, and what the gateway checks
//!
//! In `params._meta.mandate`: a [`PresentedMandate`] — a `SignedMandateGrant` and a base64 possession
//! proof. The gateway, when an operator has attached an [`ExecutionAuthority`]:
//!
//! 1. requires the grant's **holder to be the authenticated caller** — the principal the auth layer
//!    resolved, never anything the request asserts;
//! 2. verifies the grant through P2 (issued, entitled by configuration, current, possessed), with
//!    the possession proof bound to **this call** ([`possession_request`]: operation, the resource
//!    before `@`, and the arguments digest);
//! 3. runs A1's [`ExecutionGate`] at dispatch: the resource's own epoch, scope, window and operation
//!    check, and fresh revocation standing;
//! 4. binds the result into the envelope as `Established`, `Refused` or `Unknown`, and clamps the
//!    envelope's `not_after_ms` to the mandate's window.
//!
//! No authority attached ⇒ exactly the behaviour before: `mandate: None`.
//!
//! # The operation a grant must enumerate
//!
//! `{operation}:{resource before '@'}` — e.g. `skill.invoke:skill:depot/dispatch`. The part after
//! `@` is the provider the gateway resolved, which the caller cannot know in advance, so neither the
//! grant nor the proof binds it.
//!
//! # One lock
//!
//! [`ExecutionAuthority::state`] (lock-order row 43): the gate, the grant verifier's retained epochs
//! and the revocation view, together. A leaf, held for a synchronous check, never across the
//! evaluator, the evidence write or the dispatch.

use crate::mandate::Moment;
use std::sync::Mutex;

use serde::{Deserialize, Serialize};

use super::action_evaluator::MandateBinding;
use crate::knowledge::issuer::{MemberKeySource, SharedExternalIssuers, UnverifiableReason};
use mycelium_core::sig;
#[cfg(test)]
use crate::knowledge::issuer::TrustedExternalIssuers;
use crate::mandate::authority::{
    AuthorizedWork, CheckpointOffer, ExecutionDenial, ExecutionGate, RevocationView, SignedRevocationCheckpoint,
};
use crate::mandate::grant::{GrantVerdict, GrantVerifier, SignedMandateGrant};
use crate::mandate::MandateRefusal;

/// What a caller presents in `params._meta.mandate`.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct PresentedMandate {
    /// The appointment, signed by its establishing authority.
    pub grant: SignedMandateGrant,
    /// The holder's proof for this call, as a record carries a signature (one base64 string): `prove_possession` of
    /// `possession_request(operation, resource, arguments_digest)`.
    pub possession: String,
}

/// What a gateway presents in a caller envelope's **second mandate slot**, `cm` (identity-and-lifecycle I4): the
/// `call:` mandate it issued to itself for this one call — a cancellation handle, not authority a rule can require
/// (D-1) — its possession proof, and the mandate's **first revocation checkpoint**, carried beside it so a provider
/// that has never seen the checkpoint establishes the mandate without waiting for gossip. Assessed by
/// [`ExecutionAuthority::assess_call`], never by [`ExecutionAuthority::assess`].
///
/// Self-authenticating, as a [`PresentedMandate`] is: the mandate and the checkpoint are signed by the gateway's node
/// key, and the proof binds this call's operation, resource and RFC 8785 arguments digest.
#[non_exhaustive]
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct PresentedCallMandate {
    /// The `call:` mandate, signed by the gateway that holds it.
    pub grant: SignedMandateGrant,
    /// The gateway's proof for this call, as [`PresentedMandate::possession`].
    pub possession: String,
    /// The mandate's first checkpoint for its own scope. **Required**: a `call:` mandate without one cannot be
    /// established where its checkpoint has not arrived.
    pub checkpoint: SignedRevocationCheckpoint,
}

impl PresentedMandate {
    /// A grant with its holder's proof for the call it is presented on.
    pub fn new(grant: SignedMandateGrant, possession: &sig::Signature) -> Self {
        Self { grant, possession: possession.to_base64() }
    }
}

impl PresentedCallMandate {
    /// A `call:` mandate with its possession proof and its first checkpoint.
    pub fn new(grant: SignedMandateGrant, possession: &sig::Signature, checkpoint: SignedRevocationCheckpoint) -> Self {
        Self { grant, possession: possession.to_base64(), checkpoint }
    }
}

/// Why nothing is established at a node without `[tls]`.
const NO_FLEET: &str = "this node has no [tls] identity, so it is in no fleet: a mandate is signed for one fleet and counts nowhere else";

/// Why a mandate that does not parse establishes nothing.
const NOT_IN_FORM: &str = "the presented mandate is not in the 3.0 form (docs/guide/deprecations.md §280)";

/// `verdict` in words where its name does not say what to look for.
fn why_not(verdict: &GrantVerdict, by: &str) -> String {
    match verdict {
        GrantVerdict::Unverifiable(UnverifiableReason::BadSignature) => format!("{verdict:?}: it is not signed for this fleet under a key held for {by}. Another key signed it, or it was signed for another fleet"),
        GrantVerdict::WrongHolder => format!("{verdict:?}: the possession proof is not the holder's, made for this call and this fleet"),
        _ => format!("{verdict:?}"),
    }
}

/// What a caller presented as its mandate (`params._meta.mandate`).
pub(crate) enum Presented {
    /// Nothing.
    None,
    /// A mandate to assess.
    Mandate(Box<PresentedMandate>),
    /// Something that is no mandate of this form, assessed: it establishes nothing, and says why.
    Unread(Assessment),
}

impl Presented {
    /// Read what `caller` presented. **What is there and does not parse is never read as nothing presented**: the caller would be
    /// told that a mandate is missing, not that the one it sent was made for 2.x.
    pub(crate) fn read(params: &serde_json::Value, caller: &str) -> Self {
        let Some(value) = params.get("_meta").and_then(|m| m.get("mandate")).filter(|v| !v.is_null()) else { return Presented::None };
        if let Ok(presented) = serde_json::from_value::<PresentedMandate>(value.clone()) {
            return Presented::Mandate(Box::new(presented));
        }
        let binding = match serde_json::from_value::<crate::mandate::Mandate>(value["grant"]["mandate"].clone()) {
            // The appointment reads and what vouches for it does not: the finding is about that appointment.
            Ok(m) => Some(MandateBinding::unknown(m.holder.clone(), m.term.clone(), m.scope.clone(), m.epoch, NOT_IN_FORM).with_facts(Some(hex32(&m.digest())), None)),
            // Whom and what it names is not known either. The empty scope is every rule's to report (`Rule::matches`).
            Err(_) => crate::mandate::PrincipalId::new(caller).zip(crate::mandate::TermId::new("unread")).map(|(holder, term)| MandateBinding::unknown(holder, term, "", 0, NOT_IN_FORM)),
        };
        Presented::Unread(Assessment { binding, valid_until_ms: None })
    }
}

/// The resource as a grant names it: everything before the resolved provider's `@`.
pub fn resource_key(resource: &str) -> &str {
    resource.split('@').next().unwrap_or(resource)
}

/// The operation a grant must enumerate for this call: `{operation}:{resource_key}`.
pub fn mandate_operation(operation: &str, resource: &str) -> String {
    format!("{operation}:{}", resource_key(resource))
}

/// **The canonical digest of a call's arguments**, as the gateway and a provider compute it: SHA-256
/// of their RFC 8785 (JCS) form. A holder signs its possession proof over
/// `possession_request(operation, resource, &arguments_digest(&arguments))`. The SDKs export the same
/// function (`arguments_digest` / `mandateArgumentsDigest`) with shared golden vectors; this is the Rust one,
/// for a member acting under its own grant (closure plan C12 found it was crate-private).
///
/// **RFC 8785 (JCS)** since identity-and-lifecycle I3 (§9 O1) — the client signature's digest
/// ([`client_arguments_digest`](super::client_sig::client_arguments_digest)), which Rust, Python and TypeScript
/// reproduce byte for byte. It was `serde_json`'s own encoding, which writes `1e-5` where Python writes `1e-05` and
/// JavaScript `0.00001`, so a Python or TypeScript holder with such a float was refused.
/// An integer outside ±(2^53 − 1) is not bound exactly by this digest: [`ExecutionAuthority::assess_arguments`] refuses
/// it, as the grant door does.
///
/// **There is no non-cryptographic fallback.** A digest that does not bind is worse than none: a decision would look
/// bound while its arguments were swapped. A build without `tls` has no gateway preflight.
pub fn arguments_digest(arguments: &serde_json::Value) -> [u8; 32] {
    super::client_sig::client_arguments_digest(arguments)
}

/// Whether a recorded `arguments_digest` (hex) is these arguments' digest. Read by the request door's reuse, the
/// agent's wait and `dev`'s `PromptRecord::find`.
pub(crate) fn recorded_digest_matches(recorded: &serde_json::Value, arguments: &serde_json::Value) -> bool {
    recorded == hex32(&arguments_digest(arguments)).as_str()
}

/// SHA-256 of `serde_json`'s encoding: a digest of the same arguments that no verifier accepts, for the refusal tests.
#[cfg(test)]
pub(crate) fn serde_json_digest(arguments: &serde_json::Value) -> [u8; 32] {
    super::action_evaluator::arguments_digest(&serde_json::to_vec(arguments).expect("a JSON value serialises"))
}

/// The request bytes a possession proof binds to: this operation, this resource (before `@`), these
/// arguments. Tagged and length-prefixed. **Published format** — the SDKs compute it too, and a
/// golden vector pins all three.
pub fn possession_request(operation: &str, resource: &str, arguments_digest: &[u8; 32]) -> Vec<u8> {
    let mut out = b"mycelium.gateway/mandate-request/1".to_vec();
    for part in [operation.as_bytes(), resource_key(resource).as_bytes()] {
        out.extend_from_slice(&(part.len() as u32).to_le_bytes());
        out.extend_from_slice(part);
    }
    out.extend_from_slice(arguments_digest);
    out
}

use crate::mandate::authority::RevocationStanding;
use super::action_evaluator::hex32;

struct AuthorityState {
    gate: ExecutionGate,
    verifier: GrantVerifier,
    revocations: RevocationView,
    /// Identity-and-lifecycle I4: each `call:` scope this node admitted a call in, with the end of its mandate's
    /// window. A `call:` checkpoint is kept in `revocations` only for a scope held here, and until that end — not
    /// until the work ends — so a cancelled call presented again inside its window still reads revoked.
    call_windows: std::collections::HashMap<(crate::mandate::PrincipalId, String), CallWindow>,
    /// The same windows ordered by their end, so a sweep reclaims only what has expired, at most
    /// [`RECLAIM_PER_HOLD`] in one hold, without scanning what it holds.
    call_expiry: std::collections::BTreeSet<(u64, crate::mandate::PrincipalId, String)>,
    /// How many windows are held per issuing gateway, for [`MAX_CALL_WINDOWS_PER_GATEWAY`] — admitted calls' only.
    call_windows_by_gateway: std::collections::HashMap<crate::mandate::PrincipalId, usize>,
    /// Identity-and-lifecycle I4, PR 3a (#799's review, M3): windows planted by cancel-forwards, in all and per
    /// sender — a budget of their own, so no set of senders can take the windows admitted calls need.
    call_holds: usize,
    call_holds_by_gateway: std::collections::HashMap<crate::mandate::PrincipalId, usize>,
}

/// One held `call:` scope.
struct CallWindow {
    /// The end of the latest mandate window admitted in the scope.
    until: u64,
    /// The newest copy of the scope's checkpoint this node has read **from its KV** and verified: its sequence and
    /// the SHA-256 of its bytes. `None` until one is read. What a later read is compared with: the same bytes are
    /// not verified again; an older sequence, or nothing at all, where this was read is counted.
    kv: Option<(u64, [u8; 32])>,
    /// What tells the key of the scope's revocation; `None` until a call under it is presented here.
    tag: Option<CallTag>,
    /// A call was admitted and registered under the scope here (`assess_call` found its mandate established): what
    /// lets a cancel-forward answer `not_running` — this node saw the call — rather than `not_registered`.
    registered: bool,
    /// `ExecutionAuthority::stops_pushed` when the first call was registered under the scope (#956): a stop record of
    /// that call lies at or after it, so once more than this many of the oldest records have been evicted, a stop of
    /// the call may have aged out — and a cancel-forward that finds no record answers `forgotten`, not `not_running`.
    stops_at_registration: u64,
    /// Planted by a cancel-forward for a call this node had not admitted (`hold_call_revocation`): counted against
    /// [`MAX_CALL_HOLDS`] and [`MAX_CALL_HOLDS_PER_GATEWAY`], never against the windows of admitted calls.
    hold: bool,
}

/// What one hold of row 43 counted about `call:` records, reported after the hold is released (the metrics
/// recorder is never called under the lock).
#[derive(Default)]
struct CallTally {
    refused: u64,
    stale: u64,
    missing: u64,
    windows_refused: u64,
}

impl AuthorityState {
    /// Hold `scope` until `until`, or until the later end if it is held already: a second mandate on one scope with
    /// a later window moves the scope's expiry, so it is never reclaimed while that mandate can still be presented.
    /// `false`: the scope is new and a cap is reached ([`MAX_CALL_WINDOWS`], [`MAX_CALL_WINDOWS_PER_GATEWAY`]);
    /// nothing is held.
    fn keep_call_window(&mut self, authority: &crate::mandate::PrincipalId, scope: &str, until: u64) -> bool {
        let k = (authority.clone(), scope.to_string());
        match self.call_windows.get_mut(&k) {
            Some(w) if w.until >= until => {}
            Some(w) => {
                self.call_expiry.remove(&(w.until, k.0.clone(), k.1.clone()));
                self.call_expiry.insert((until, k.0.clone(), k.1.clone()));
                w.until = until;
            }
            None => {
                let by_gateway = self.call_windows_by_gateway.get(authority).copied().unwrap_or(0);
                // Holds are budgeted apart (`keep_call_hold`): they never count against an admitted call's room.
                if self.call_windows.len() - self.call_holds >= MAX_CALL_WINDOWS || by_gateway >= MAX_CALL_WINDOWS_PER_GATEWAY {
                    return false;
                }
                self.call_windows_by_gateway.insert(authority.clone(), by_gateway + 1);
                self.call_expiry.insert((until, k.0.clone(), k.1.clone()));
                self.call_windows.insert(k, CallWindow { until, kv: None, tag: None, registered: false, stops_at_registration: 0, hold: false });
            }
        }
        true
    }

    /// A cancel-forward's hold for a scope this node holds no window for (#799's review, M3): inside
    /// [`MAX_CALL_HOLDS`] in all and [`MAX_CALL_HOLDS_PER_GATEWAY`] for its sender. `false`: at either, nothing held.
    fn keep_call_hold(&mut self, authority: &crate::mandate::PrincipalId, scope: &str, until: u64) -> bool {
        let by_sender = self.call_holds_by_gateway.get(authority).copied().unwrap_or(0);
        if self.call_holds >= MAX_CALL_HOLDS || by_sender >= MAX_CALL_HOLDS_PER_GATEWAY {
            return false;
        }
        self.call_holds += 1;
        self.call_holds_by_gateway.insert(authority.clone(), by_sender + 1);
        self.call_expiry.insert((until, authority.clone(), scope.to_string()));
        self.call_windows.insert((authority.clone(), scope.to_string()), CallWindow { until, kv: None, tag: None, registered: false, stops_at_registration: 0, hold: true });
        true
    }

    /// Forget one held `call:` scope: its window, its counters and what the revocation view holds for it.
    fn forget_call_window(&mut self, authority: &crate::mandate::PrincipalId, scope: &str) {
        let Some(w) = self.call_windows.remove(&(authority.clone(), scope.to_string())) else { return };
        self.call_expiry.remove(&(w.until, authority.clone(), scope.to_string()));
        self.revocations.forget(authority, scope);
        let (total, per) = if w.hold { (Some(&mut self.call_holds), &mut self.call_holds_by_gateway) } else { (None, &mut self.call_windows_by_gateway) };
        if let Some(t) = total {
            *t -= 1;
        }
        if let Some(count) = per.get_mut(authority) {
            *count -= 1;
            if *count == 0 {
                per.remove(authority);
            }
        }
    }

    /// Forget up to [`RECLAIM_PER_HOLD`] `call:` scopes whose window has ended: the window, the scope's
    /// newest checkpoint and its revoked set. Past its window a `call:` mandate is refused out of window whatever
    /// its checkpoint says, so nothing a forgotten scope held still decides anything. Returns how many it forgot;
    /// [`RECLAIM_PER_HOLD`] means more may be expired. After a leap of the clock ([`Moment::may_forget`]) those that came after it go as they end:
    /// the table refuses calls when it is full, and the leap is not believed for two hours.
    fn reclaim_call_windows(&mut self, now: Moment) -> usize {
        let least = crate::mandate::PrincipalId::new("\0").expect("not empty");
        let mut n = 0;
        while n < RECLAIM_PER_HOLD {
            let before = self.call_expiry.first().filter(|e| e.0 < now.forget_ms);
            let Some(first) = before.or_else(|| now.since_leap().into_iter().find_map(|(from, to)| self.call_expiry.range((from, least.clone(), String::new())..).next().filter(|e| e.0 < to))).cloned() else { break };
            self.call_expiry.remove(&first);
            self.forget_call_window(&first.1, &first.2);
            n += 1;
        }
        n
    }

    /// **Take this node's KV copy of a held `call:` scope's checkpoint** — `bytes` as the key holds them, `None`
    /// for no value. The one place a KV copy is used (the owner-signed rule: verified at read). Nothing for a scope
    /// with no window.
    ///
    /// - The same bytes as the copy last verified: nothing to do.
    /// - A copy that does not parse, whose body names another gateway or scope than its key, or whose signature is
    ///   not that gateway's — **whatever its sequence** — is treated as absent and counted `refused`.
    /// - A copy the gateway did sign whose sequence is **below** the newest this node holds for the scope — an old
    ///   checkpoint written back over a newer one — is counted `stale`. It changes nothing: revocation is monotonic.
    /// - **No value** where this node has read a verified copy before — a tombstone — is counted `missing`.
    /// - Otherwise it is offered, and remembered as the copy last read.
    #[allow(clippy::too_many_arguments)]
    fn take_kv_copy(
        &mut self,
        by: &crate::mandate::PrincipalId,
        scope: &str,
        bytes: Option<&[u8]>,
        now: Moment,
        fleet: sig::FleetId,
        members: &impl MemberKeySource,
        external: &crate::knowledge::issuer::TrustedExternalIssuers,
        tally: &mut CallTally,
    ) {
        use sha2::Digest as _;
        let key = (by.clone(), scope.to_string());
        let Some(read) = self.call_windows.get(&key).map(|w| w.kv) else { return };
        let Some(bytes) = bytes else {
            if read.is_some() {
                tally.missing += 1;
            }
            return;
        };
        let digest: [u8; 32] = sha2::Sha256::digest(bytes).into();
        if read.is_some_and(|(_, d)| d == digest) {
            return;
        }
        let Ok(signed) = serde_json::from_slice::<SignedRevocationCheckpoint>(bytes) else {
            tally.refused += 1;
            return;
        };
        let c = &signed.checkpoint;
        if c.authority != *by || c.scope != scope {
            tally.refused += 1;
            return;
        }
        let (policy, clock) = (self.gate.freshness(), self.gate.clock());
        // Offered whatever its sequence: `offer` verifies the signature before it looks at the sequence, so a forged
        // copy at or below the held sequence is seen as forged, not skipped as old.
        match self.revocations.offer(&signed, &policy, clock, now, fleet, members, external) {
            CheckpointOffer::Unverifiable(_) => {
                tally.refused += 1;
                return;
            }
            CheckpointOffer::Replayed { held } if c.seq < held => tally.stale += 1,
            _ => {}
        }
        if let Some(w) = self.call_windows.get_mut(&key)
            && w.kv.is_none_or(|(seq, _)| c.seq >= seq)
        {
            w.kv = Some((c.seq, digest));
        }
    }

    /// **Take what this node's KV holds at a held `call:` scope's revocation key** (#1225): offered if it is the gateway's own checkpoint
    /// for the scope, else counted `refused`, as [`take_kv_copy`](Self::take_kv_copy) does. That something stands there at all is for a new
    /// call's admission to act on ([`ExecutionAuthority::assess_call`]); a deletion says nothing about a call that runs.
    #[allow(clippy::too_many_arguments)]
    fn take_kv_revocation(
        &mut self,
        by: &crate::mandate::PrincipalId,
        scope: &str,
        bytes: Option<&[u8]>,
        now: Moment,
        fleet: sig::FleetId,
        members: &impl MemberKeySource,
        external: &crate::knowledge::issuer::TrustedExternalIssuers,
        tally: &mut CallTally,
    ) {
        let Some(bytes) = bytes else { return };
        let Some(signed) = serde_json::from_slice::<SignedRevocationCheckpoint>(bytes).ok().filter(|s| s.checkpoint.authority == *by && s.checkpoint.scope == scope) else {
            tally.refused += 1;
            return;
        };
        // Held already: not verified again with each write at the key.
        if self.revocations.holds(by, scope, signed.checkpoint.seq) {
            return;
        }
        let (policy, clock) = (self.gate.freshness(), self.gate.clock());
        if matches!(self.revocations.offer(&signed, &policy, clock, now, fleet, members, external), CheckpointOffer::Unverifiable(_)) {
            tally.refused += 1;
        }
    }
}

/// The most `call:` scopes one hold of lock-order row 43 reclaims (identity-and-lifecycle I4).
/// [`ExecutionAuthority::sweep`] repeats such holds until nothing expired is left, so this bounds each hold and not
/// how fast a node forgets.
pub const RECLAIM_PER_HOLD: usize = 1_024;

/// The most `call:` scopes a node holds windows for at once (identity-and-lifecycle I4). A call whose window
/// would be one more is not established (and counted, `call_windows_refused`): under a cancellable rule it is
/// refused, so memory is bounded and nothing runs uncancellable for want of room. With the term capped at
/// [`CALL_TERM_MAX_BYTES`](crate::mandate::grant::CALL_TERM_MAX_BYTES) a held scope was **measured at about 1.4 KiB
/// of resident memory** in this view (I4's PR 4, 2026-11-20, 60 000 scopes, release, Apple M2 Max; counted by
/// structure it is under 1 KiB), so the cap is about 345 MiB here — and the two records of each call in the node's
/// KV are about 1.7 KiB more until their gateway collects them
/// (`docs/operations/what-is-proven.md#call-window-memory`).
pub const MAX_CALL_WINDOWS: usize = 262_144;

/// The most `call:` scopes held for one issuing gateway — the envelope replay window's size, so one gateway cannot
/// take the whole of [`MAX_CALL_WINDOWS`]. At the default 300 s window that is about 218 calls a second, sustained,
/// from one gateway to one provider.
pub const MAX_CALL_WINDOWS_PER_GATEWAY: usize = 65_536;

/// The most revocations a provider holds for calls it has not admitted, planted by cancel-forwards
/// (identity-and-lifecycle I4, PR 3a; #799's review, M3): a budget apart from [`MAX_CALL_WINDOWS`], so a sender that
/// sends cancels for calls it never sent here takes nothing an admitted call needs. Each is held at most
/// `GRANT_TTL_CAP_SECS` (3 600 s). Past it a forward's revocation is not held (`NotHeld`, counted
/// `call_holds_refused`), and a call admitted later under the term reads the KV record.
pub const MAX_CALL_HOLDS: usize = 16_384;

/// The most such holds for one sender: 16 senders at their share fill [`MAX_CALL_HOLDS`], and none of them touches
/// the windows of admitted calls. At the 3 600 s hold, about one cancel-before-arrival every 3.5 s, sustained, per
/// gateway per provider.
pub const MAX_CALL_HOLDS_PER_GATEWAY: usize = 1_024;

/// What [`ExecutionAuthority::hold_call_revocation`] did with a cancel-forward's checkpoint.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum CallRevocationHeld {
    /// The term is held revoked here: running work under it is stopped by the sweep, a later admission refused.
    /// `registered`: a call under the term was admitted and registered here before — this node saw it.
    Held { registered: bool },
    /// This node holds as many windows as it keeps: nothing is held, and a later admission reads the KV record.
    NotHeld,
    /// Not a revoking checkpoint of its sender's for one `call:{term}` scope.
    Malformed,
    /// It did not verify under its gateway's node key (or is dated in the future); nothing is held.
    NotVerified,
}

/// A stop record with the mandate whose lapse stopped the work (identity-and-lifecycle I4; the maintainer's decision
/// of 2026-11-12, Q1), from [`ExecutionAuthority::named_stop_records`].
/// [`StopRecord`](crate::mandate::authority::StopRecord) itself is unchanged. A call registered under a client's grant
/// and its gateway's `call:` mandate has two registrations, and only a cancelled one writes a record — so the record
/// names which of the two stopped it.
#[non_exhaustive]
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct NamedStop {
    /// The issuer (`established_by`) of the mandate the work was registered under — for a `call:` mandate, its
    /// gateway: terms are `c{n}` of each gateway's own clock and collide across gateways (#799's review, L1).
    pub established_by: Option<String>,
    /// The scope of the mandate the work was registered under. `None`: it was registered under none.
    pub scope: Option<String>,
    /// That mandate's term.
    pub term: Option<String>,
    /// The three moments of the stop.
    pub record: crate::mandate::authority::StopRecord,
}

/// A gateway's execution authority: attached with `GossipAgent::with_execution_authority`.
pub struct ExecutionAuthority {
    state: Mutex<AuthorityState>,
    /// Shared (identity-and-lifecycle I1): the node's client-certificate fold feeds client holders' current keys here.
    external: SharedExternalIssuers,
    /// Closure plan C8: installed epochs that survive a restart, if attached.
    durable: std::sync::OnceLock<std::sync::Arc<crate::mandate::authority::DurableEpochs>>,
    /// Closure plan C10, lock-order row 48: work admitted under a mandate and still running. Leaf:
    /// never held while row 43 (`state`) is, and never across a handler.
    running: Mutex<std::collections::HashMap<u64, Running>>,
    next_work: std::sync::atomic::AtomicU64,
    /// Closure plan C10, lock-order row 49: stop records of cancelled work, newest last, bounded. Leaf.
    stops: Mutex<std::collections::VecDeque<NamedStop>>,
    /// How many stop records have ever been pushed, and how many of the oldest have been evicted at
    /// [`STOP_RECORDS_KEPT`] (#956). Both are written under row 49 only; they are atomics so `assess_call` (under row 43)
    /// and a cancel-forward's answer can read them without taking row 49. A call registered when `stops_pushed` was `n`
    /// has its stop record, if any, at an index `>= n`; once `stops_evicted > n` that record may have aged out, and the
    /// provider can no longer say the call finished on its own (`CallWindow::stops_at_registration`).
    stops_pushed: std::sync::atomic::AtomicU64,
    stops_evicted: std::sync::atomic::AtomicU64,
    /// Notified when a piece of running work ends (its guard dropped): what a cancel-forward waits on before it
    /// answers that the work it asked to stop has stopped (identity-and-lifecycle I4, PR 3). Not a lock.
    ended: tokio::sync::Notify,
    /// Adopter-surface X3 (second PR), lock-order row 70: the grants this authority has admitted once, by scope, term
    /// and door — the single-use claim's atomic half (the marker under the request in the KV is its durable half).
    /// Leaf, µs.
    used_grants: Mutex<std::collections::HashMap<(String, String, String, String), u64>>,
    /// Identity-and-lifecycle I4: copies of a `call:` checkpoint read from the KV and not used — see
    /// [`call_checkpoints_refused`](Self::call_checkpoints_refused).
    call_checkpoints_refused: std::sync::atomic::AtomicU64,
    /// See [`call_checkpoints_stale`](Self::call_checkpoints_stale).
    call_checkpoints_stale: std::sync::atomic::AtomicU64,
    /// See [`call_checkpoints_missing`](Self::call_checkpoints_missing).
    call_checkpoints_missing: std::sync::atomic::AtomicU64,
    /// See [`call_windows_refused`](Self::call_windows_refused).
    call_windows_refused: std::sync::atomic::AtomicU64,
    /// See [`call_holds_refused`](Self::call_holds_refused).
    call_holds_refused: std::sync::atomic::AtomicU64,
    /// Test-only: KV reads made for `call:` checkpoints, and rescans of the held windows (exit 16 counts them).
    #[cfg(test)]
    pub(crate) call_kv_reads: std::sync::atomic::AtomicU64,
    #[cfg(test)]
    pub(crate) call_rescans: std::sync::atomic::AtomicU64,
    /// Test-only: revocations this authority was told of by their arrival, before any reader of the store.
    #[cfg(test)]
    pub(crate) told_on_arrival: std::sync::atomic::AtomicU64,
    /// Test-only: written keys the feeder has taken from its queue and dealt with — how a test knows it has caught up.
    #[cfg(test)]
    pub(crate) call_keys_seen: std::sync::atomic::AtomicU64,
}

/// What is said of a grant with something else than its issuer's revocation at its revocation key: a deletion, or what somebody else
/// wrote. No call runs under it. It stays *not established* and is not a refusal by name as a revocation is: nobody entitled to has
/// said that the grant is revoked.
pub(crate) const GRANT_BARRED: &str = "something was written where only the grant's revocation is";

/// The same for a call: something other than its gateway's revocation stands at its revocation key ([`call_revocation_key`]).
pub(crate) const CALL_BARRED: &str = "something was written where only the call's revocation is";

/// The key a grant's checkpoints are written under by the issuing gateway: `grant/{holder segment}/{request}/checkpoint`.
pub(crate) fn grant_checkpoint_key(grant: &crate::mandate::Mandate) -> String {
    format!("grant/{}/{}/checkpoint", grant_holder_segment(grant.holder.as_str()), grant.term.as_str())
}

/// Does the grant read at `{base}/issued` — `base` is `grant/{holder segment}/{request}` — answer that request? It is a
/// grant, its term is the key's request, its scope is `grant:{request}` and its holder's segment is the key's. Every grant is signed for the request it answers, so a genuine grant copied under another request's key
/// fails here: the owner-signed rule's (b), the body against the key, which a signature alone does not give. Read by
/// the revoke route, the agent's wait and the status route; I4's collector makes the same comparison
/// (`call_issuer::verified_grant`).
///
/// A term holding `/` never answers: the request is one key segment at both decision routes, and without the rule a
/// holder `node:x/y` with term `r1` and a holder `node:x` with term `y/r1` would answer the same key (#819's review).
pub(crate) fn grant_answers_key(grant: &crate::mandate::Mandate, base: &str) -> bool {
    !grant.term.as_str().contains('/')
        && grant.is_grant()
        && grant.scope == format!("{}{}", crate::mandate::grant::GRANT_SCOPE_PREFIX, grant.term.as_str())
        && base == format!("grant/{}/{}", grant_holder_segment(grant.holder.as_str()), grant.term.as_str())
}

/// The reads of `…/issued` records — reads, not records: a client polls — that a reader treated as absent because they did not answer the key they were read at, or (at
/// the revoke route) did not verify — counted where an operator reads them (`grant_issued_refused` on `/stats`). In
/// memory, so zero again after a restart.
#[derive(Default)]
pub(crate) struct IssuedRefused {
    /// The revoke route: not this node's signature, another holder, or another request's grant.
    pub(crate) revoke: std::sync::atomic::AtomicU64,
    /// The agent's wait: another request's grant, read as no answer yet.
    pub(crate) agent_wait: std::sync::atomic::AtomicU64,
    /// `GET /gateway/grants/request/{request}`: another request's grant, read as no answer.
    pub(crate) status: std::sync::atomic::AtomicU64,
}

impl IssuedRefused {
    pub(crate) fn note(counter: &std::sync::atomic::AtomicU64) {
        counter.fetch_add(1, std::sync::atomic::Ordering::Relaxed);
    }
}

/// A grant holder as one `grant/` key segment (identity-and-lifecycle I1): a node principal (`node:{ip}:{port}`) is
/// written as it is, as every grant before I1 was; any other principal — a client's `token:{issuer}/{name}`, which
/// holds a `/` — as the lowercase hex of its bytes. The two never collide: hex has no `:`.
pub(crate) fn grant_holder_segment(holder: &str) -> String {
    if holder.starts_with("node:") {
        holder.to_string()
    } else {
        holder.bytes().map(|b| format!("{b:02x}")).collect()
    }
}

/// The holder a `grant/` key segment names ([`grant_holder_segment`]'s inverse): `None` for a segment that is
/// neither a node principal nor the canonical hex of a UTF-8 principal.
pub(crate) fn grant_holder_from_segment(segment: &str) -> Option<String> {
    if segment.starts_with("node:") {
        return (!segment.contains('/')).then(|| segment.to_string());
    }
    if segment.is_empty() || !segment.len().is_multiple_of(2) || !segment.bytes().all(|b| b.is_ascii_digit() || (b'a'..=b'f').contains(&b)) {
        return None;
    }
    let bytes: Option<Vec<u8>> = (0..segment.len()).step_by(2).map(|i| u8::from_str_radix(&segment[i..i + 2], 16).ok()).collect();
    let holder = String::from_utf8(bytes?).ok()?;
    // A node principal hex-encoded is not canonical: it is written literally.
    (!holder.starts_with("node:") && !holder.is_empty()).then_some(holder)
}

/// The holder a supervisor's door names in its `{agent}` path segment, as `(key segment, principal)`: the key
/// segment as [`grant_holder_segment`] writes it, **or the principal itself** — the request record's `agent`, which
/// the SDKs' `grant_decide` / `grant_revoke` put in the path (percent-encoded, so a client principal's `/` stays in
/// one segment; #743's review, item 2). A client principal holds a `:`, which no hex segment does, so the two
/// readings never meet. `None` for neither.
pub(crate) fn grant_holder_from_path(agent: &str) -> Option<(String, String)> {
    if agent.starts_with("node:") {
        return grant_holder_from_segment(agent).map(|p| (agent.to_string(), p));
    }
    if agent.contains(':') {
        let segment = grant_holder_segment(agent);
        return (grant_holder_from_segment(&segment).as_deref() == Some(agent)).then(|| (segment, agent.to_string()));
    }
    grant_holder_from_segment(agent).map(|p| (agent.to_string(), p))
}

/// **Feed one grant's checkpoint from the KV into `authority`** (adopter-surface X3, second PR): the issuing node
/// writes the grant's revocation checkpoint beside the grant — the first at issue (nothing revoked), the next to
/// revoke — and it travels by gossip; a verifier that has not seen it holds the grant `Unknown`. Offering is
/// monotonic (a lower sequence is ignored), so feeding before every assessment is safe and cheap. Nothing is fed
/// for a mandate that is not a grant.
pub(crate) fn feed_grant_checkpoint(ctx: &super::TaskCtx, authority: &ExecutionAuthority, grant: &crate::mandate::Mandate, now: Moment) {
    if !grant.is_grant() {
        return;
    }
    for key in [grant_checkpoint_key(grant), super::grant_revocations::revocation_key(&grant_base(grant))] {
        if let Some(bytes) = mycelium_core::ops::kv_get(ctx, &key)
            && let Ok(signed) = serde_json::from_slice::<crate::mandate::authority::SignedRevocationCheckpoint>(&bytes)
            // The grant's own issuer's, for this grant: what is verified is kept.
            && signed.checkpoint.authority == grant.established_by
            && signed.checkpoint.scope == grant.scope
        {
            let _ = authority.offer_checkpoint(&signed, now, super::fleet_of(ctx), &super::gateway_member_keys(ctx));
        }
    }
}

/// `assessment` of a presented grant, unless **something stands at the grant's revocation key** (#1167): then it is not established, whoever
/// wrote that. For a new call only: work under way is stopped by the issuer's signature, in [`ExecutionAuthority::sweep`].
pub(crate) fn unless_barred(ctx: &super::TaskCtx, grant: &crate::mandate::Mandate, mut assessment: Assessment) -> Assessment {
    if grant.is_grant()
        && let Some(binding) = assessment.binding.as_mut().filter(|b| b.state == super::action_evaluator::MandateState::Established)
        && super::grant_revocations::is_barred(ctx, &grant_base(grant))
    {
        binding.state = super::action_evaluator::MandateState::Unknown(GRANT_BARRED.into());
    }
    assessment
}

/// The key of a grant's request, under which its other records are: `grant/{holder segment}/{request}`.
fn grant_base(grant: &crate::mandate::Mandate) -> String {
    format!("grant/{}/{}", grant_holder_segment(grant.holder.as_str()), grant.term.as_str())
}

/// The checkpoint and the revocation of every grant with work running here, offered to `authority` where it does not hold them.
pub(crate) fn feed_running_grants(ctx: &super::TaskCtx, authority: &ExecutionAuthority) {
    for grant in authority.running_grants() {
        // Its revocation is sequence 2, and there is no third.
        if !authority.holds_checkpoint(&grant.established_by, &grant.scope, 2) {
            feed_grant_checkpoint(ctx, authority, &grant, ctx.hlc.moment());
        }
    }
}

/// The owned key family a `call:` mandate's records live under (identity-and-lifecycle I4):
/// `call/{gateway segment}/{term}/…`, written by the issuing gateway.
pub(crate) const CALL_KEY_PREFIX: &str = "call/";

/// The key of a `call:` mandate's checkpoint — the first, then the revoking one:
/// `call/{gateway segment}/{term}/checkpoint`. `gateway` is the issuing gateway's principal (`node:{id}`), written
/// as [`grant_holder_segment`] writes a holder; `term` is the mandate's, which its scope `call:{term}` repeats.
pub(crate) fn call_checkpoint_key(gateway: &str, term: &str) -> String {
    format!("{CALL_KEY_PREFIX}{}/{term}/checkpoint", grant_holder_segment(gateway))
}

/// **What tells a call's revocation key**: a hash of the signature on the call's mandate. Nobody can work it out before the gateway has signed,
/// and the KV does not say it, where the term stands for everybody to read and the next one can be guessed. The provider works it out from
/// the mandate it is handed. So the key is known to the gateway, to the provider, and to a node that relays the call to it.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) struct CallTag([u8; 16]);

impl CallTag {
    pub(crate) fn of(grant: &SignedMandateGrant) -> Self {
        use sha2::Digest as _;
        let hash = sha2::Sha256::new().chain_update(b"mycelium call/revoked ").chain_update(grant.signature.to_base64()).finalize();
        let mut tag = [0; 16];
        tag.copy_from_slice(&hash[..16]);
        Self(tag)
    }

    pub(crate) fn to_hex(self) -> String {
        self.0.iter().map(|b| format!("{b:02x}")).collect()
    }

    pub(crate) fn from_hex(hex: &str) -> Option<Self> {
        if hex.len() != 32 || !hex.bytes().all(|b| matches!(b, b'0'..=b'9' | b'a'..=b'f')) {
            return None;
        }
        let mut tag = [0; 16];
        for (i, b) in tag.iter_mut().enumerate() {
            *b = u8::from_str_radix(&hex[2 * i..2 * i + 2], 16).ok()?;
        }
        Some(Self(tag))
    }
}

/// The key of a `call:` mandate's revocation (#1225): `call/{gateway segment}/{term}/revoked-{tag}`. The gateway writes the revoking checkpoint
/// here as well as over the first one. **Whatever stands here ends the call for a provider it has not reached yet**, a deletion too, so a
/// member that hides the revocation here refuses the call itself. Only the gateway's signature stops a call that runs.
pub(crate) fn call_revocation_key(gateway: &str, term: &str, tag: &CallTag) -> String {
    format!("{CALL_KEY_PREFIX}{}/{term}/revoked-{}", grant_holder_segment(gateway), tag.to_hex())
}

/// Is `key` a call's revocation key, of whatever tag?
pub(crate) fn is_call_revocation(key: &str) -> bool {
    key.rsplit_once('/').is_some_and(|(_, leaf)| leaf.strip_prefix("revoked-").is_some_and(|tag| CallTag::from_hex(tag).is_some()))
}

/// Is `key` one of the two a call's checkpoints are written at?
pub(crate) fn holds_call_checkpoints(key: &str) -> bool {
    key.ends_with("/checkpoint") || is_call_revocation(key)
}

/// The `(issuing gateway, scope)` that a call's checkpoint or revocation key names; `None` for any other key.
pub(crate) fn call_key_scope(key: &str) -> Option<(crate::mandate::PrincipalId, String)> {
    let rest = key.strip_prefix(CALL_KEY_PREFIX).filter(|_| holds_call_checkpoints(key))?;
    let (segment, term) = rest.rsplit_once('/')?.0.rsplit_once('/')?;
    let by = crate::mandate::PrincipalId::new(grant_holder_from_segment(segment)?)?;
    (!term.is_empty()).then(|| (by, format!("{}{term}", crate::mandate::grant::CALL_SCOPE_PREFIX)))
}

/// How many written keys the `call:` feeder queues before it falls back to re-reading the windows it holds.
const CALL_FEED_QUEUE: usize = 4_096;
/// How many held windows the fallback re-reads per hold of row 43, and between yields.
const CALL_RESCAN_PER_HOLD: usize = 256;

/// The `call:` feeder's subscription (identity-and-lifecycle I4, exit 16): the keys written under `call/…/checkpoint`
/// and `call/…/revoked-…` on this node, in a bounded queue, and a wake. The KV's prefix watch coalesces and carries no key, so the keys are
/// taken where the watch's predicate sees them; when the queue is full a flag is raised and the feeder re-reads the
/// windows it holds instead.
pub(crate) struct CallFeed {
    keys: tokio::sync::mpsc::Receiver<std::sync::Arc<str>>,
    lagged: std::sync::Arc<std::sync::atomic::AtomicBool>,
    wake: tokio::sync::watch::Receiver<u64>,
}

impl CallFeed {
    /// Subscribe on `ctx`'s KV.
    pub(crate) fn subscribe(ctx: &std::sync::Arc<super::TaskCtx>) -> Self {
        let (tx, keys) = tokio::sync::mpsc::channel(CALL_FEED_QUEUE);
        let lagged = std::sync::Arc::new(std::sync::atomic::AtomicBool::new(false));
        let raise = std::sync::Arc::clone(&lagged);
        let wake = mycelium_core::kv_handle::KvHandle::from_core(std::sync::Arc::clone(&ctx.core)).subscribe_prefix_with_predicate(
            CALL_KEY_PREFIX,
            move |k: &str| {
                if !holds_call_checkpoints(k) {
                    return false;
                }
                // Never blocks: the store calls this as it applies a write. Through the channel seam, so a replay drops
                // the keys the recording dropped.
                if mycelium_core::sim_seam::chan_try_send("authority/call-feed", &tx, std::sync::Arc::from(k)) != mycelium_core::sim_seam::ChanVerdict::Sent {
                    raise.store(true, std::sync::atomic::Ordering::Release);
                }
                true
            },
        );
        Self { keys, lagged, wake }
    }

    /// Resolves when a `call:` checkpoint has been written since the last wake. `false`: the KV is gone.
    pub(crate) async fn changed(&mut self) -> bool {
        self.wake.changed().await.is_ok()
    }
}

/// **Read the `call:` checkpoints that changed, for the windows this node holds** (identity-and-lifecycle I4,
/// exit 16) — run on each wake of a [`CallFeed`]. For each written key it asks whether this node holds that call's
/// window (one map lookup under row 43) and reads the key only if it does, so its work follows the writes that
/// concern this node, not the `call:` checkpoints the fleet's KV holds nor the windows this node holds. It yields
/// to the runtime every 64 keys. When the queue overflowed it re-reads every held window instead, 256 per hold of
/// row 43, yielding between holds and taking the keys written meanwhile.
pub(crate) async fn feed_call_checkpoints(ctx: &std::sync::Arc<super::TaskCtx>, authority: &ExecutionAuthority, feed: &mut CallFeed) {
    let mut members: Option<std::collections::HashMap<crate::node_id::NodeId, crate::knowledge::issuer::MemberKeys>> = None;
    let mut read = |by: &crate::mandate::PrincipalId, scope: &str, key: &str| {
        if !authority.holds_call_window(by, scope) {
            return;
        }
        // The member keys are built once per wake, and only when a written key is one this node holds.
        let members = members.get_or_insert_with(|| super::gateway_member_keys(ctx));
        authority.read_call_checkpoint(by, scope, ctx.hlc.moment(), super::fleet_of(ctx), members, key, || mycelium_core::ops::kv_get(ctx, key));
    };
    // The written keys queued so far, each read if this node holds its window; a yield every 64.
    macro_rules! drain {
        () => {{
            let mut n = 0usize;
            while let Ok(key) = feed.keys.try_recv() {
                if let Some((by, scope)) = call_key_scope(&key) {
                    read(&by, &scope, &key);
                }
                // Counted once the key has been dealt with, so a test that waits on it waits for the read too.
                #[cfg(test)]
                authority.call_keys_seen.fetch_add(1, std::sync::atomic::Ordering::Relaxed);
                n += 1;
                if n.is_multiple_of(64) {
                    tokio::task::yield_now().await;
                }
            }
        }};
    }
    // The fallback: the queue overflowed, so some written key was dropped. What is queued is discarded — the walk
    // reads every held window's current value — and the windows are walked in short holds. Keys written while it
    // walks are taken between holds, so the queue does not fill behind a long walk; if it overflows all the same,
    // the flag is up again and the walk repeats.
    while feed.lagged.swap(false, std::sync::atomic::Ordering::AcqRel) {
        while feed.keys.try_recv().is_ok() {}
        #[cfg(test)]
        authority.call_rescans.fetch_add(1, std::sync::atomic::Ordering::Relaxed);
        let mut after = None;
        loop {
            let chunk = authority.held_call_scopes_after(after.as_ref(), CALL_RESCAN_PER_HOLD);
            let Some(last) = chunk.last().cloned() else { break };
            for (_, by, scope) in &chunk {
                let Some(term) = scope.strip_prefix(crate::mandate::grant::CALL_SCOPE_PREFIX) else { continue };
                read(by, scope, &call_checkpoint_key(by.as_str(), term));
                if let Some(tag) = authority.call_tag(by, scope) {
                    read(by, scope, &call_revocation_key(by.as_str(), term, &tag));
                }
            }
            after = Some(last);
            tokio::task::yield_now().await;
            drain!();
        }
    }
    drain!();
}

/// One piece of running work (closure plan C10).
struct Running {
    work: AuthorizedWork,
    cancel: std::sync::Arc<tokio::sync::Notify>,
    cancelled: std::sync::Arc<std::sync::atomic::AtomicBool>,
    requested_ms: std::sync::Arc<std::sync::atomic::AtomicU64>,
    /// The agent doing the work promised to stop ([`WorkGuard::unconfirmed`] clears it): what a cancel-forward's
    /// answer reads to say whether the stop it reports is confirmed (identity-and-lifecycle I4, PR 3).
    confirms: bool,
}

/// How many stop records an authority keeps for measurement.
const STOP_RECORDS_KEPT: usize = 1024;

/// **Work running under a mandate** (Boundary H closure plan C10), from
/// [`ExecutionAuthority::begin`]. While it lives, the authority's sweep re-checks the work's mandate
/// (A1: epoch, scope, window, operation, revocation standing); the first failed check cancels it.
/// Dropping the guard ends the work: if it was cancelled, that drop is the **confirmed** stop and is
/// recorded for [`drain_report`](crate::mandate::authority::drain_report).
pub struct WorkGuard {
    authority: std::sync::Arc<ExecutionAuthority>,
    id: u64,
    cancel: std::sync::Arc<tokio::sync::Notify>,
    cancelled: std::sync::Arc<std::sync::atomic::AtomicBool>,
    requested_ms: std::sync::Arc<std::sync::atomic::AtomicU64>,
    acknowledged_ms: std::sync::Arc<std::sync::atomic::AtomicU64>,
    now_ms: std::sync::Arc<dyn Fn() -> u64 + Send + Sync>,
    /// The agent doing the work declared that it stops — the door drops the work, or the receiver promised to race
    /// the lapse — so the guard's drop is a **confirmed** stop. `false` ([`unconfirmed`](Self::unconfirmed)): the
    /// drop is only the work's release, recorded with no confirmation and no acknowledgement it did not make.
    confirms: bool,
}

impl std::fmt::Debug for WorkGuard {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("WorkGuard").field("id", &self.id).field("cancelled", &self.is_cancelled()).finish()
    }
}

impl WorkGuard {
    /// This work's stop is not the library's to confirm (identity-and-lifecycle I4; #794's review): the agent doing it
    /// made no promise to stop — an `rpc_rx` receiver that did not declare it, a forwarded or streamed call. Its drop is
    /// recorded as a release: `confirmed_ms` none, and `acknowledged_ms` only if the work acknowledged.
    pub(crate) fn unconfirmed(mut self) -> Self {
        self.confirms = false;
        // Row 48, flat: the registration says so too, for a cancel-forward's answer (`call_registrations`).
        if let Some(r) = self.authority.running.lock().unwrap_or_else(|e| e.into_inner()).get_mut(&self.id) {
            r.confirms = false;
        }
        self
    }

    /// **This work's stop is the node's own, and confirmed** (identity-and-lifecycle I4, PR 3b; #806's review, L7): the
    /// node held the work and never handed it to the agent that would have done it (a streamed call cancelled while it
    /// still waited in the stream's queue), so its drop is a stop the node itself saw complete, whatever that agent
    /// would have promised.
    pub(crate) fn confirmed_by_node(mut self) -> Self {
        self.confirms = true;
        // Row 48, flat, as `unconfirmed`.
        if let Some(r) = self.authority.running.lock().unwrap_or_else(|e| e.into_inner()).get_mut(&self.id) {
            r.confirms = true;
        }
        self
    }

    /// When the authority asked this work to stop, on its own clock — `None` while it has not.
    pub(crate) fn stop_requested_ms(&self) -> Option<u64> {
        match self.requested_ms.load(std::sync::atomic::Ordering::Acquire) {
            0 => None,
            t => Some(t),
        }
    }

    /// Has the authority cancelled this work?
    pub fn is_cancelled(&self) -> bool {
        self.cancelled.load(std::sync::atomic::Ordering::Acquire)
    }

    /// Resolves when the authority cancels this work (at once if it already has), and records **nothing**: for the
    /// node's own stop at a door where another agent does the work (identity-and-lifecycle I4, PR 3b) — the node
    /// stops waiting, and its seeing the request is not the work's acknowledgement.
    pub(crate) async fn stop_asked(&self) {
        let notified = self.cancel.notified();
        tokio::pin!(notified);
        notified.as_mut().enable();
        if !self.is_cancelled() {
            notified.await;
        }
    }

    /// Resolves when the authority cancels this work (at once if it already has), and records that
    /// the work **acknowledged** the cancellation.
    pub async fn cancelled(&self) {
        let notified = self.cancel.notified();
        tokio::pin!(notified);
        notified.as_mut().enable();
        if !self.is_cancelled() {
            notified.await;
        }
        let _ = self.acknowledged_ms.compare_exchange(
            0,
            (self.now_ms)().max(1),
            std::sync::atomic::Ordering::AcqRel,
            std::sync::atomic::Ordering::Acquire,
        );
    }
}

impl Drop for WorkGuard {
    fn drop(&mut self) {
        // **A cancelled guard keeps its stop record before its registration goes; an uncancelled one goes in the same
        // hold that saw it uncancelled** (#816's review and its confirm round, R1). A reader that finds no registration
        // under a term reads the stop record next (`call_cancel::answer`): with the registration removed first, a
        // cancel-forward between the two steps found neither and answered a stopped call `not_running`. And the
        // cancelled flag is set only by `sweep`, under row 48 — so the guard reads it and, if it is clear, removes the
        // registration in that one hold: no sweep can cancel work that has already ended, and the provider never says
        // it stopped work it did not ask to stop. When a cancel and a completion race, whichever takes row 48 first
        // decides: the guard (the call completed: no record, and a forward answers `not_running`), or the sweep (the
        // stop was asked before the work ended: a record, and `stopped` — the rung `CancelClass::Stopped` names, "the
        // work promised to stop and has ended", #799's L4). Flat acquisitions (rows 48, 49, 48), none held across another.
        #[cfg(test)]
        call_hooks::fire(&self.authority, call_hooks::Stage::BeforeEndingCheck);
        let mandate = {
            let mut running = self.authority.running.lock().unwrap_or_else(|e| e.into_inner());
            if self.is_cancelled() {
                Some(running.get(&self.id).and_then(|r| r.work.mandate.clone()))
            } else {
                running.remove(&self.id);
                None
            }
        };
        if let Some(mandate) = mandate {
            let at = |v: &std::sync::atomic::AtomicU64| match v.load(std::sync::atomic::Ordering::Acquire) {
                0 => None,
                t => Some(t),
            };
            let now = (self.now_ms)();
            let record = NamedStop {
                established_by: mandate.as_ref().map(|m| m.established_by.as_str().to_string()),
                scope: mandate.as_ref().map(|m| m.scope.clone()),
                term: mandate.as_ref().map(|m| m.term.as_str().to_string()),
                // A drop confirms a stop only where the agent doing the work promised to stop; elsewhere the library
                // records what it saw — the release — and claims nothing about the work.
                record: crate::mandate::authority::StopRecord {
                    requested_ms: at(&self.requested_ms),
                    acknowledged_ms: if self.confirms { at(&self.acknowledged_ms).or(Some(now)) } else { at(&self.acknowledged_ms) },
                    confirmed_ms: self.confirms.then_some(now),
                },
            };
            let mut stops = self.authority.stops.lock().unwrap_or_else(|e| e.into_inner());
            // #956: the counts move under row 49, with the record, so a reader that found no record under row 49 and
            // then reads `stops_evicted` sees every eviction that could have taken it.
            if stops.len() == STOP_RECORDS_KEPT {
                stops.pop_front();
                self.authority.stops_evicted.fetch_add(1, std::sync::atomic::Ordering::SeqCst);
            }
            stops.push_back(record);
            self.authority.stops_pushed.fetch_add(1, std::sync::atomic::Ordering::SeqCst);
            drop(stops);
            #[cfg(test)]
            call_hooks::fire(&self.authority, call_hooks::Stage::StopRecordedBeforeRemoval);
            self.authority.running.lock().unwrap_or_else(|e| e.into_inner()).remove(&self.id);
        }
        // A cancel-forward waiting for this work to end is woken (identity-and-lifecycle I4, PR 3).
        self.authority.ended.notify_waiters();
    }
}

impl std::fmt::Debug for ExecutionAuthority {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("ExecutionAuthority").finish_non_exhaustive()
    }
}

/// The finding for one call.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Assessment {
    /// What goes into the envelope's `mandate`.
    pub binding: Option<MandateBinding>,
    /// The mandate's `valid_until_ms`, to clamp the envelope's window to.
    pub valid_until_ms: Option<u64>,
}

impl ExecutionAuthority {
    /// An authority over `gate` (A1) and `verifier` (P2), trusting `external` for authorities and
    /// holders on the configured-external path.
    ///
    /// `external` is a [`TrustedExternalIssuers`](crate::knowledge::issuer::TrustedExternalIssuers) or a
    /// [`SharedExternalIssuers`]; attached to a node, the authority's set is fed each client principal's current key
    /// (identity-and-lifecycle I1), so a grant held by a client verifies.
    pub fn new(gate: ExecutionGate, verifier: GrantVerifier, external: impl Into<SharedExternalIssuers>) -> Self {
        let external = external.into();
        Self {
            state: Mutex::new(AuthorityState {
                gate,
                verifier,
                revocations: RevocationView::new(),
                call_windows: std::collections::HashMap::new(),
                call_expiry: std::collections::BTreeSet::new(),
                call_windows_by_gateway: std::collections::HashMap::new(),
                call_holds: 0,
                call_holds_by_gateway: std::collections::HashMap::new(),
            }),
            external,
            durable: std::sync::OnceLock::new(),
            running: Mutex::new(std::collections::HashMap::new()),
            next_work: std::sync::atomic::AtomicU64::new(1),
            stops: Mutex::new(std::collections::VecDeque::new()),
            stops_pushed: std::sync::atomic::AtomicU64::new(0),
            stops_evicted: std::sync::atomic::AtomicU64::new(0),
            ended: tokio::sync::Notify::new(),
            used_grants: Mutex::new(std::collections::HashMap::new()),
            call_checkpoints_refused: std::sync::atomic::AtomicU64::new(0),
            call_checkpoints_stale: std::sync::atomic::AtomicU64::new(0),
            call_checkpoints_missing: std::sync::atomic::AtomicU64::new(0),
            call_windows_refused: std::sync::atomic::AtomicU64::new(0),
            call_holds_refused: std::sync::atomic::AtomicU64::new(0),
            #[cfg(test)]
            call_kv_reads: std::sync::atomic::AtomicU64::new(0),
            #[cfg(test)]
            call_rescans: std::sync::atomic::AtomicU64::new(0),
            #[cfg(test)]
            told_on_arrival: std::sync::atomic::AtomicU64::new(0),
            #[cfg(test)]
            call_keys_seen: std::sync::atomic::AtomicU64::new(0),
        }
    }

    /// **Claim one use of a grant at `door`** (adopter-surface X3, second PR): `true` the first time this authority
    /// sees the grant — its holder, scope and term — at that door, `false` afterwards. A grant admits one call at
    /// each enforcement point; the gateway and the provider each claim their own use of the same call, and a second
    /// presentation at either is refused `GrantUsed`. The in-memory map is the atomic half (two concurrent
    /// presentations meet here) and is pruned by the sweep once `valid_until_ms` has passed; the door writes a marker
    /// under the request so a restart — or the pruning — does not forget the use.
    pub fn claim_grant_use(&self, holder: &str, scope: &str, term: &str, door: &str, valid_until_ms: u64) -> bool {
        let mut used = self.used_grants.lock().unwrap_or_else(|e| e.into_inner());
        let key = (holder.to_string(), scope.to_string(), term.to_string(), door.to_string());
        if used.contains_key(&key) {
            return false;
        }
        used.insert(key, valid_until_ms);
        true
    }

    /// Release a claim made by [`claim_grant_use`](Self::claim_grant_use) whose work never ran because the use could
    /// not be recorded durably (external review 2026-10-31, R3): nothing ran, so the use is not spent, and a retry
    /// after the disk is repaired runs once. A restart gives the same answer, since no marker was written.
    pub fn release_grant_use(&self, holder: &str, scope: &str, term: &str, door: &str) {
        let mut used = self.used_grants.lock().unwrap_or_else(|e| e.into_inner());
        used.remove(&(holder.to_string(), scope.to_string(), term.to_string(), door.to_string()));
    }

    /// Does this node take grants for `request` from `authority`, by configuration?
    #[cfg(all(feature = "gateway", feature = "tls"))]
    pub(crate) fn takes_grants_from(&self, request: &str, authority: &crate::mandate::PrincipalId) -> bool {
        self.state.lock().unwrap_or_else(|e| e.into_inner()).verifier.is_entitled(&format!("{}{request}", crate::mandate::grant::GRANT_SCOPE_PREFIX), authority)
    }

    /// Is every term `c` revokes known to be revoked here?
    #[cfg(all(feature = "gateway", feature = "tls"))]
    pub(crate) fn knows_revoked(&self, c: &crate::mandate::authority::RevocationCheckpoint) -> bool {
        self.state.lock().unwrap_or_else(|e| e.into_inner()).revocations.knows_revoked(c)
    }

    /// Does this authority already hold a checkpoint of `authority` for `scope` at or past `seq`?
    pub fn holds_checkpoint(&self, authority: &crate::mandate::PrincipalId, scope: &str, seq: u64) -> bool {
        self.state.lock().unwrap_or_else(|e| e.into_inner()).revocations.holds(authority, scope, seq)
    }

    /// **Admit running work under this authority** (closure plan C10). Until the returned guard is
    /// dropped, [`sweep`](Self::sweep) re-checks `work`'s mandate, and cancels it at the first check
    /// that fails. `now_ms` is the caller's clock, read when the guard records a stop.
    pub fn begin(
        self: &std::sync::Arc<Self>,
        work: AuthorizedWork,
        now_ms: std::sync::Arc<dyn Fn() -> u64 + Send + Sync>,
    ) -> WorkGuard {
        use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};
        let id = self.next_work.fetch_add(1, Ordering::Relaxed);
        let cancel = std::sync::Arc::new(tokio::sync::Notify::new());
        let cancelled = std::sync::Arc::new(AtomicBool::new(false));
        let requested_ms = std::sync::Arc::new(AtomicU64::new(0));
        let acknowledged_ms = std::sync::Arc::new(AtomicU64::new(0));
        self.running.lock().unwrap_or_else(|e| e.into_inner()).insert(
            id,
            Running {
                work,
                cancel: std::sync::Arc::clone(&cancel),
                cancelled: std::sync::Arc::clone(&cancelled),
                requested_ms: std::sync::Arc::clone(&requested_ms),
                confirms: true,
            },
        );
        WorkGuard { authority: std::sync::Arc::clone(self), id, cancel, cancelled, requested_ms, acknowledged_ms, now_ms, confirms: true }
    }

    /// **Re-check every piece of running work now** (closure plan C10): the same A1 check as at
    /// admission, so expiry, revocation, a stale revocation view and a superseded epoch all stop work
    /// that is already running. Returns how many were cancelled by this sweep. The agent runs it
    /// every [`sweep_interval_ms`](Self::sweep_interval_ms).
    pub fn sweep(&self, now: impl Into<Moment>) -> usize {
        let now = now.into();
        use std::sync::atomic::Ordering;
        // The single-use claims of grants whose window has passed (the marker on the WAL keeps the durable half).
        self.used_grants.lock().unwrap_or_else(|e| e.into_inner()).retain(|_, until| *until > now.forget_ms);
        // Snapshot under row 48, check under row 43, cancel under row 48: never both at once.
        let snapshot: Vec<(u64, AuthorizedWork)> = self
            .running
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .iter()
            .filter(|(_, r)| !r.cancelled.load(Ordering::Acquire))
            .map(|(id, r)| (*id, r.work.clone()))
            .collect();
        // Identity-and-lifecycle I4: the `call:` scopes whose window has passed are forgotten, in holds of row 43 of
        // at most `RECLAIM_PER_HOLD` each, repeated until none is left — so a hold stays short and a node admitting
        // calls faster than one hold's worth per sweep still catches up. Work under a forgotten scope is past its
        // mandate's window and is denied below by that, whatever the view still holds.
        // The holds run one after another: `sweep` is synchronous and does not yield between them. Each is released
        // before the next is taken, so another taker of row 43 can get in between, but nothing here makes it wait
        // its turn; at the caps the whole drain was measured at 89 ms (lock-order row 43).
        while self.state.lock().unwrap_or_else(|e| e.into_inner()).reclaim_call_windows(now) == RECLAIM_PER_HOLD {}
        let denied: Vec<u64> = {
            let st = self.state.lock().unwrap_or_else(|e| e.into_inner());
            snapshot
                .into_iter()
                .filter(|(_, w)| match &w.mandate {
                    // Adopter-surface X3 (second PR): work under a **grant** is judged as `assess` judges a grant — its
                    // own window and its issuer's checkpoint for the grant's scope — not by the resource gate, whose
                    // scope and epoch rules a grant's own scope would fail at the first sweep (a defect of the first PR,
                    // unobserved because no granted handler ran longer than one sweep interval).
                    // A `call:` mandate's work the same way (identity-and-lifecycle I4): a cancel is its term revoked.
                    Some(m) if m.is_grant() || m.is_call() => {
                        now.ended_ms > w.not_after_ms
                            // A `call:` registration is cancellable only while its window is held, so it never
                            // outlives the mandate's own window, whatever `not_after_ms` it was registered with.
                            || (m.is_call() && now.ended_ms > m.valid_until_ms)
                            || matches!(st.revocations.grant_standing(&m.established_by, &m.scope, &m.term), RevocationStanding::Revoked)
                    }
                    _ => st.gate.check(w, &st.revocations, now).is_err(),
                })
                .map(|(id, _)| id)
                .collect()
        };
        let running = self.running.lock().unwrap_or_else(|e| e.into_inner());
        let mut n = 0;
        for id in denied {
            if let Some(r) = running.get(&id)
                && !r.cancelled.swap(true, Ordering::AcqRel)
            {
                r.requested_ms.store(now.ended_ms.max(1), Ordering::Release);
                r.cancel.notify_waiters();
                n += 1;
            }
        }
        n
    }

    /// How often the agent sweeps running work: a twentieth of the freshness window *F*, within
    /// 100 ms and 5 s. The drain bound for a cancellable handler is this, plus *s*, plus the
    /// handler's own time to stop.
    pub fn sweep_interval_ms(&self) -> u64 {
        (self.state.lock().unwrap_or_else(|e| e.into_inner()).gate.freshness().freshness_ms / 20).clamp(100, 5_000)
    }

    /// [`sweep`](Self::sweep) at every [`sweep_interval_ms`](Self::sweep_interval_ms), for as long as it is polled.
    pub(crate) async fn keep_sweeping<M: Into<Moment>>(&self, now: impl Fn() -> M) {
        loop {
            mycelium_core::sim_seam::sleep_ms("authority/sweep", self.sweep_interval_ms()).await;
            self.sweep(now());
        }
    }

    /// Stop records of cancelled work (the newest `1024`), for measuring T_drain with
    /// [`drain_report`](crate::mandate::authority::drain_report).
    pub fn stop_records(&self) -> Vec<crate::mandate::authority::StopRecord> {
        self.stops.lock().unwrap_or_else(|e| e.into_inner()).iter().map(|s| s.record).collect()
    }

    /// [`stop_records`](Self::stop_records), each with the scope and term of the mandate the stopped work was
    /// registered under (identity-and-lifecycle I4): which mandate's lapse stopped it.
    pub fn named_stop_records(&self) -> Vec<NamedStop> {
        self.stops.lock().unwrap_or_else(|e| e.into_inner()).iter().cloned().collect()
    }

    /// The grants under which work is running, each once.
    #[cfg(all(feature = "gateway", feature = "tls"))]
    fn running_grants(&self) -> Vec<crate::mandate::Mandate> {
        let running = self.running.lock().unwrap_or_else(|e| e.into_inner());
        let of: std::collections::BTreeMap<_, _> = running.values().filter_map(|r| r.work.mandate.as_ref()).filter(|m| m.is_grant()).map(|m| ((&m.established_by, &m.term), m)).collect();
        of.into_values().cloned().collect()
    }

    /// Work currently running under this authority.
    pub fn running_count(&self) -> usize {
        self.running.lock().unwrap_or_else(|e| e.into_inner()).len()
    }

    /// **Record when this reader started** (closure plan C8). From here on, only revocation
    /// checkpoints issued since `now_ms` (less 2*s*) may refresh freshness, so an old checkpoint
    /// replayed after a restart cannot make a revoked appointment read as current.
    /// `GossipAgent::with_execution_authority` calls it at attach time. It resets the revocation view,
    /// which at attach time holds nothing anyway.
    pub fn mark_started(&self, now_ms: u64) {
        self.state.lock().unwrap_or_else(|e| e.into_inner()).revocations = RevocationView::started_at(now_ms);
    }

    /// **Keep installed epochs across restarts** (closure plan C8). The journal's floor for this
    /// gate's scope is installed now, if it is higher than what is configured; later epochs go through
    /// [`install_epoch_durably`](Self::install_epoch_durably). Set once.
    /// Whether installed epochs are journalled before they take effect (`with_durable_epochs`).
    pub fn has_durable_epochs(&self) -> bool {
        self.durable.get().is_some()
    }

    pub fn with_durable_epochs(&self, durable: std::sync::Arc<crate::mandate::authority::DurableEpochs>) {
        let mut st = self.state.lock().unwrap_or_else(|e| e.into_inner());
        if let Some(floor) = durable.floor(st.gate.scope()) {
            st.gate.install_epoch(floor);
        }
        drop(st);
        let _ = self.durable.set(durable);
    }

    /// Give the durable epochs' file back, if there are any ([`DurableEpochs::close`](crate::mandate::authority::DurableEpochs)).
    #[cfg(feature = "compliance")]
    pub(crate) fn close_durable_epochs(&self) -> Option<super::journal::Owned> {
        self.durable.get().and_then(|d| d.close())
    }

    /// Install a later epoch, **journalled first** when durable epochs are attached, so a restart
    /// cannot fall back below it. Without them, the same as [`install_epoch`](Self::install_epoch).
    pub async fn install_epoch_durably(&self, epoch: u64) -> Result<bool, crate::agent::journal::JournalError> {
        if let Some(d) = self.durable.get() {
            let scope = self.state.lock().unwrap_or_else(|e| e.into_inner()).gate.scope().to_string();
            d.record(&scope, epoch).await?;
        }
        Ok(self.install_epoch(epoch))
    }

    /// The authority's external issuers — the handle the node's client-certificate fold feeds (identity-and-lifecycle
    /// I1). A clone is the same set.
    pub fn external_issuers(&self) -> SharedExternalIssuers {
        self.external.clone()
    }

    /// Offer a revocation checkpoint, at `now_ms`, at a node of `fleet` (`GossipAgent::fleet_id`).
    ///
    /// The fleet is an argument here and in each assessment, not of [`new`](Self::new): an authority is attached before the node
    /// starts, and a node that makes its CA at its first start has no fleet's id before that. `None`, a node without `[tls]`,
    /// establishes nothing.
    pub fn offer_checkpoint(
        &self,
        signed: &SignedRevocationCheckpoint,
        now: impl Into<Moment>,
        fleet: Option<sig::FleetId>,
        members: &impl MemberKeySource,
    ) -> CheckpointOffer {
        let now = now.into();
        let Some(fleet) = fleet else { return CheckpointOffer::Unverifiable(UnverifiableReason::NoFleet) };
        // A snapshot, taken before the state lock: the shared set's lock is never held with another (lock-order row 77).
        let external = self.external.read().clone();
        let mut st = self.state.lock().unwrap_or_else(|e| e.into_inner());
        let st = &mut *st;
        // Identity-and-lifecycle I4: a `call:` checkpoint is kept only for a scope this node admitted a call in and
        // still holds the window of — checked under the same hold as the offer, so nothing is planted for a scope the
        // sweep has reclaimed or another node's call.
        let c = &signed.checkpoint;
        if c.scope.starts_with(crate::mandate::grant::CALL_SCOPE_PREFIX) && !st.call_windows.contains_key(&(c.authority.clone(), c.scope.clone())) {
            return CheckpointOffer::NotHeld;
        }
        let (policy, clock) = (st.gate.freshness(), st.gate.clock());
        st.revocations.offer(signed, &policy, clock, now, fleet, members, &external)
    }

    /// **Copies of a `call:` checkpoint read from this node's KV and not used** (identity-and-lifecycle I4), since
    /// this authority was built: one that did not parse, named another gateway or scope than its key, or was not
    /// signed by that gateway's node key — whatever its sequence. Each was treated as absent. Any fleet member can
    /// write the key (Layer I detects, it does not prevent), so a rising count is a member writing under another
    /// gateway's `call/` keys, or a gateway whose key this node does not hold. Counted per read of new bytes.
    /// `GET /stats` `call_checkpoints_refused`; `mycelium_call_checkpoints_refused_total`.
    pub fn call_checkpoints_refused(&self) -> u64 {
        self.call_checkpoints_refused.load(std::sync::atomic::Ordering::Relaxed)
    }

    /// **Older copies of a `call:` checkpoint read where this node holds a newer one**: signed by the gateway, with
    /// a sequence below the newest this node has for the scope — the first checkpoint written back over the
    /// revoking one. It moves nothing here (a revocation seen stays seen), but a provider that reads the key for the
    /// first time afterwards sees the call as not revoked, so a rising count is a member hiding cancels. `GET /stats`
    /// `call_checkpoints_stale`; `mycelium_call_checkpoints_stale_total`.
    pub fn call_checkpoints_stale(&self) -> u64 {
        self.call_checkpoints_stale.load(std::sync::atomic::Ordering::Relaxed)
    }

    /// **Reads of a `call:` checkpoint's key that found no value where this node had read a verified copy**: the
    /// key was tombstoned, which no gateway does inside a call's window. `GET /stats` `call_checkpoints_missing`;
    /// `mycelium_call_checkpoints_missing_total`.
    pub fn call_checkpoints_missing(&self) -> u64 {
        self.call_checkpoints_missing.load(std::sync::atomic::Ordering::Relaxed)
    }

    /// **`call:` mandates not established because this node holds as many windows as it keeps**
    /// ([`MAX_CALL_WINDOWS`], [`MAX_CALL_WINDOWS_PER_GATEWAY`]). `GET /stats` `call_windows_refused`;
    /// `mycelium_call_windows_refused_total`.
    pub fn call_windows_refused(&self) -> u64 {
        self.call_windows_refused.load(std::sync::atomic::Ordering::Relaxed)
    }

    /// **Cancel-forwards whose revocation was not held** because this node holds as many as it keeps for calls it has
    /// not admitted (`MAX_CALL_HOLDS`, 16 384, and `MAX_CALL_HOLDS_PER_GATEWAY`, 1 024; #799's review, M3). `GET
    /// /stats` `call_holds_refused`; `mycelium_call_holds_refused_total`.
    pub fn call_holds_refused(&self) -> u64 {
        self.call_holds_refused.load(std::sync::atomic::Ordering::Relaxed)
    }

    /// Report what a hold counted — after the hold: the metrics recorder is not called under row 43.
    fn note_calls(&self, tally: &CallTally) {
        use std::sync::atomic::Ordering::Relaxed;
        for (n, counter, _name) in [
            (tally.refused, &self.call_checkpoints_refused, "mycelium_call_checkpoints_refused_total"),
            (tally.stale, &self.call_checkpoints_stale, "mycelium_call_checkpoints_stale_total"),
            (tally.missing, &self.call_checkpoints_missing, "mycelium_call_checkpoints_missing_total"),
            (tally.windows_refused, &self.call_windows_refused, "mycelium_call_windows_refused_total"),
        ] {
            if n > 0 {
                counter.fetch_add(n, Relaxed);
                #[cfg(feature = "metrics")]
                metrics::counter!(_name).increment(n);
            }
        }
    }

    /// **Hold a revoking checkpoint a cancel-forward carried** (identity-and-lifecycle I4, PR 3): the term its
    /// issuing gateway `by` revoked, taken here from the gateway itself rather than from the KV, under one hold of
    /// row 43. The checkpoint must be `by`'s, for a `call:{term}` scope, and list that term revoked; it is verified
    /// under `by`'s node key as any offered checkpoint is.
    ///
    /// A scope this node already holds a window for keeps it. A scope it does not — the call has not reached it yet,
    /// or never will — is held **until the checkpoint's `issued_at_ms` + `GRANT_TTL_CAP_SECS`**: a `call:` mandate
    /// is minted before its revocation and its window is at most the cap, so no mandate of that term can be
    /// presented after that, and a call admitted later under it is refused `Revoked` whatever the KV says. At
    /// [`MAX_CALL_WINDOWS`] or [`MAX_CALL_WINDOWS_PER_GATEWAY`] nothing is held (`NotHeld`). A checkpoint that does
    /// not verify plants nothing: a window inserted for it is taken back under the same hold.
    pub(crate) fn hold_call_revocation(
        &self,
        by: &crate::mandate::PrincipalId,
        signed: &SignedRevocationCheckpoint,
        now: impl Into<Moment>,
        fleet: Option<sig::FleetId>,
        members: &impl MemberKeySource,
    ) -> CallRevocationHeld {
        let now = now.into();
        let c = &signed.checkpoint;
        let Some(term) = c.scope.strip_prefix(crate::mandate::grant::CALL_SCOPE_PREFIX) else { return CallRevocationHeld::Malformed };
        let Some(term_id) = crate::mandate::TermId::new(term) else { return CallRevocationHeld::Malformed };
        if c.authority != *by || !c.revoked.contains(&term_id) {
            return CallRevocationHeld::Malformed;
        }
        let Some(fleet) = fleet else { return CallRevocationHeld::NotVerified };
        let external = self.external.read().clone();
        let mut guard = self.state.lock().unwrap_or_else(|e| e.into_inner());
        let st = &mut *guard;
        let key = (by.clone(), c.scope.clone());
        let held = st.call_windows.get(&key).map(|w| w.registered);
        let inserted = held.is_none();
        if inserted {
            let until = c.issued_at_ms.saturating_add(crate::mandate::grant::GRANT_TTL_CAP_SECS * 1_000);
            // A hold, budgeted apart from the windows of admitted calls (#799's review, M3).
            if !st.keep_call_hold(by, &c.scope, until) {
                drop(guard);
                self.call_holds_refused.fetch_add(1, std::sync::atomic::Ordering::Relaxed);
                #[cfg(feature = "metrics")]
                metrics::counter!("mycelium_call_holds_refused_total").increment(1);
                return CallRevocationHeld::NotHeld;
            }
        }
        let (policy, clock) = (st.gate.freshness(), st.gate.clock());
        let _ = st.revocations.offer(signed, &policy, clock, now, fleet, members, &external);
        if matches!(st.revocations.grant_standing(by, &c.scope, &term_id), RevocationStanding::Revoked) {
            return CallRevocationHeld::Held { registered: held.unwrap_or(false) };
        }
        if inserted {
            // Nothing verified: take back what this call planted.
            st.forget_call_window(by, &c.scope);
        }
        CallRevocationHeld::NotVerified
    }

    /// The work running here under `by`'s `call:` `scope`, as `(confirmed, unconfirmed)` registrations: whether the
    /// agent doing each promised to stop (a [`WorkGuard`] not made [`unconfirmed`](WorkGuard::unconfirmed)). One
    /// pass under row 48.
    pub(crate) fn call_registrations(&self, by: &crate::mandate::PrincipalId, scope: &str) -> (usize, usize) {
        let running = self.running.lock().unwrap_or_else(|e| e.into_inner());
        let mut out = (0, 0);
        for r in running.values() {
            if r.work.mandate.as_ref().is_some_and(|m| m.is_call() && m.established_by == *by && m.scope == scope) {
                if r.confirms {
                    out.0 += 1;
                } else {
                    out.1 += 1;
                }
            }
        }
        out
    }

    /// **The newest stop record of work under `by`'s `scope` and term `term`**, if this authority keeps one: `Some(true)` a
    /// confirmed stop, `Some(false)` a release it could not confirm. One pass under row 49. Records are the newest
    /// [`STOP_RECORDS_KEPT`] (1 024), so under load an older stop has aged out and this answers `None`.
    pub(crate) fn call_stop_recorded(&self, by: &crate::mandate::PrincipalId, scope: &str, term: &str) -> Option<bool> {
        let stops = self.stops.lock().unwrap_or_else(|e| e.into_inner());
        stops
            .iter()
            .rev()
            .find(|s| s.established_by.as_deref() == Some(by.as_str()) && s.scope.as_deref() == Some(scope) && s.term.as_deref() == Some(term))
            .map(|s| s.record.confirmed_ms.is_some())
    }

    /// **May a stop of the call registered under `by`'s `scope` have aged out of the records this authority keeps?**
    /// (#956.) Asked by a cancel-forward's answer once [`call_stop_recorded`](Self::call_stop_recorded) found no record
    /// and nothing runs under the scope: `false` only where no record pushed since the scope's first registration has
    /// been evicted — then a stop of it would still be found, and "it finished on its own" is this provider's to say.
    /// `true` where one has, or where the scope's window is no longer held (nothing here to read the mark from). One
    /// lookup under row 43, then an atomic read; row 49 is not taken.
    pub(crate) fn call_stop_may_be_forgotten(&self, by: &crate::mandate::PrincipalId, scope: &str) -> bool {
        let mark = self.state.lock().unwrap_or_else(|e| e.into_inner()).call_windows.get(&(by.clone(), scope.to_string())).map(|w| w.stops_at_registration);
        match mark {
            Some(mark) => self.stops_evicted.load(std::sync::atomic::Ordering::SeqCst) > mark,
            None => true,
        }
    }

    /// Test hook (#956): evict every stop record this authority keeps, counted as [`STOP_RECORDS_KEPT`]'s eviction is —
    /// what a busy provider does to an older record once 1 024 newer stops are recorded.
    #[cfg(test)]
    pub(crate) fn evict_stop_records(&self) {
        let mut stops = self.stops.lock().unwrap_or_else(|e| e.into_inner());
        let n = stops.len() as u64;
        stops.clear();
        self.stops_evicted.fetch_add(n, std::sync::atomic::Ordering::SeqCst);
    }

    /// Resolves the next time a piece of running work ends — or at once, if one ends between this call and the
    /// first poll: the waiter is enabled before it returns. Pair with [`call_registrations`](Self::call_registrations)
    /// in a loop.
    pub(crate) fn work_ended(&self) -> impl std::future::Future<Output = ()> + '_ {
        let mut notified = Box::pin(self.ended.notified());
        notified.as_mut().enable();
        notified
    }

    /// Does this authority hold a window for `scope` of `by`? One lookup under row 43.
    pub(crate) fn holds_call_window(&self, by: &crate::mandate::PrincipalId, scope: &str) -> bool {
        self.state.lock().unwrap_or_else(|e| e.into_inner()).call_windows.contains_key(&(by.clone(), scope.to_string()))
    }

    /// What tells the revocation key of `by`'s `scope`, where a call under it was presented here.
    fn call_tag(&self, by: &crate::mandate::PrincipalId, scope: &str) -> Option<CallTag> {
        self.state.lock().unwrap_or_else(|e| e.into_inner()).call_windows.get(&(by.clone(), scope.to_string()))?.tag
    }

    /// **Read what this node's KV holds at `key`, one of the two of a held `call:` scope, and take it** — the feeder's step. `read`
    /// returns its bytes; it is called under row 43, as `assess_call`'s read is, so a read and
    /// what is done with it cannot interleave with another reader's, and it must take no lock. Nothing is read for a
    /// scope with no window.
    #[allow(clippy::too_many_arguments)] // one record's facts
    pub(crate) fn read_call_checkpoint(
        &self,
        by: &crate::mandate::PrincipalId,
        scope: &str,
        now: Moment,
        fleet: Option<sig::FleetId>,
        members: &impl MemberKeySource,
        key: &str,
        read: impl FnOnce() -> Option<bytes::Bytes>,
    ) {
        let Some(fleet) = fleet else { return };
        let external = self.external.read().clone();
        let mut tally = CallTally::default();
        {
            let mut st = self.state.lock().unwrap_or_else(|e| e.into_inner());
            if !st.call_windows.contains_key(&(by.clone(), scope.to_string())) {
                return;
            }
            #[cfg(test)]
            self.call_kv_reads.fetch_add(1, std::sync::atomic::Ordering::Relaxed);
            let bytes = read();
            if is_call_revocation(key) {
                st.take_kv_revocation(by, scope, bytes.as_deref(), now, fleet, members, &external, &mut tally);
            } else {
                st.take_kv_copy(by, scope, bytes.as_deref(), now, fleet, members, &external, &mut tally);
            }
        }
        self.note_calls(&tally);
    }

    /// Up to `limit` held `call:` scopes after `after`, in expiry order — the feeder's fallback walks the windows in
    /// holds this short instead of copying them all under one.
    pub(crate) fn held_call_scopes_after(
        &self,
        after: Option<&(u64, crate::mandate::PrincipalId, String)>,
        limit: usize,
    ) -> Vec<(u64, crate::mandate::PrincipalId, String)> {
        use std::ops::Bound;
        let st = self.state.lock().unwrap_or_else(|e| e.into_inner());
        let from = after.map_or(Bound::Unbounded, Bound::Excluded);
        st.call_expiry.range((from, Bound::Unbounded)).take(limit).cloned().collect()
    }

    /// What the revocation view holds: `(newest checkpoints, revoked sets, call: windows)`. Each admitted `call:`
    /// scope counts one of each until its window is reclaimed (identity-and-lifecycle I4, exit 9).
    pub fn view_sizes(&self) -> (usize, usize, usize) {
        let st = self.state.lock().unwrap_or_else(|e| e.into_inner());
        let (newest, revoked) = st.revocations.sizes();
        (newest, revoked, st.call_windows.len())
    }

    /// **Assess a call's `call:` mandate** (identity-and-lifecycle I4) — the envelope's second slot, `cm`. `gateway`
    /// is the principal of the gateway whose envelope carried it, `node:{via}`, which the caller established from
    /// the frame's verified sender. `read_local` is given the key of the scope's checkpoint
    /// (`call/{gateway}/{term}/checkpoint`) and of its revocation (`…/revoked-{tag}`, `CallTag`), and returns what this node's own KV holds there:
    /// `None` where nothing was ever written, `Some(None)` for a deletion. It
    /// is called **inside** the hold, see below, so it must take no lock. The bytes are not trusted: they are used
    /// only if they parse, name the gateway and scope of their key, and are signed by that gateway.
    ///
    /// Lock-order row 43 is taken **once**, and under that one hold, in this order:
    ///
    /// 1. the mandate is verified: the scope is `call:{term}`, the term one key segment of at most 64 bytes; its
    ///    `established_by` and `holder` are both `gateway` (D-6 — no entitlement table is read); its signature; its
    ///    window, no longer than `GRANT_TTL_CAP_SECS`; the possession proof over this call's operation, resource and
    ///    **RFC 8785** arguments digest (the kind is new, so no pre-I3 form is accepted); and it enumerates that one
    ///    operation and no other;
    /// 2. the scope's **window is inserted** — or, at [`MAX_CALL_WINDOWS`] or [`MAX_CALL_WINDOWS_PER_GATEWAY`], the
    ///    mandate is not established and the refusal counted;
    /// 3. `read_local` is called, for both keys;
    /// 4. the carried checkpoint is offered, and the KV's copy taken: verified, and counted if it is forged,
    ///    misplaced, older than what this node holds, or gone where one was read
    ///    ([`call_checkpoints_refused`](Self::call_checkpoints_refused),
    ///    [`call_checkpoints_stale`](Self::call_checkpoints_stale),
    ///    [`call_checkpoints_missing`](Self::call_checkpoints_missing));
    /// 5. the term is judged: `Established`, [`MandateRefusal::Revoked`], or `Unknown` — so too where anything stands at the revocation
    ///    key that is not the gateway's revocation (`CALL_BARRED`).
    ///
    /// The order closes a race (N2): a revoking checkpoint applied to the KV before step 3 is read there; one
    /// applied after it reaches the feeder, which reads the key only for a held window and takes row 43 to ask — so
    /// it waits for this hold and then finds the window. A mandate that does not verify plants nothing.
    ///
    /// Up to four signature checks run under the hold — the mandate, its possession proof, the carried checkpoint,
    /// and the KV's copy when its bytes are new — each tried against every key this node retains for the gateway.
    ///
    /// Nothing here is retained across a restart (D-4): the next admission's `read_local` re-reads the KV. A
    /// restarted node therefore has nothing to compare a KV copy with, and an older or absent copy is not detected
    /// there.
    #[allow(clippy::too_many_arguments)]
    pub fn assess_call(
        &self,
        gateway: &str,
        operation: &str,
        resource: &str,
        arguments: &serde_json::Value,
        presented: &PresentedCallMandate,
        now: impl Into<Moment>,
        fleet: Option<sig::FleetId>,
        members: &impl MemberKeySource,
        read_local: impl Fn(&str) -> Option<Option<bytes::Bytes>>,
    ) -> Assessment {
        let now = now.into();
        let m = &presented.grant.mandate;
        let digest_hex = hex32(&m.digest());
        let unknown = |why: String| Assessment {
            binding: Some(
                MandateBinding::unknown(m.holder.clone(), m.term.clone(), m.scope.clone(), m.epoch, why)
                    .with_facts(Some(digest_hex.clone()), None),
            ),
            valid_until_ms: Some(m.valid_until_ms),
        };
        let refused = |r: MandateRefusal| Assessment {
            binding: Some(
                MandateBinding::refused(m.holder.clone(), m.term.clone(), m.scope.clone(), m.epoch, r)
                    .with_facts(Some(digest_hex.clone()), None),
            ),
            valid_until_ms: Some(m.valid_until_ms),
        };
        let Some(fleet) = fleet else { return unknown(NO_FLEET.into()) };
        if !m.is_call() {
            return unknown("the second mandate slot holds a mandate that is not a call: mandate".into());
        }
        let Ok(proof) = sig::Signature::from_base64(&presented.possession) else {
            return unknown("the possession proof is not a signature in the form a record carries".into());
        };
        if super::client_sig::holds_unsafe_integer(arguments) {
            return refused(MandateRefusal::UnsafeInteger);
        }
        let carried = &presented.checkpoint;
        if carried.checkpoint.authority != m.established_by || carried.checkpoint.scope != m.scope {
            return unknown("the carried checkpoint is not for this mandate's authority and scope".into());
        }
        let request = possession_request(operation, resource, &arguments_digest(arguments));
        let key = call_checkpoint_key(m.established_by.as_str(), m.term.as_str());
        let tag = CallTag::of(&presented.grant);
        let revocation_key = call_revocation_key(m.established_by.as_str(), m.term.as_str(), &tag);
        // A snapshot, taken before the state lock: the shared set's lock is never held with another (lock-order row 77).
        let external = self.external.read().clone();
        let mut tally = CallTally::default();
        let assessment = 'held: {
            let mut st = self.state.lock().unwrap_or_else(|e| e.into_inner());
            let st = &mut *st;
            // 1. The mandate verifies, or nothing is planted.
            match crate::mandate::grant::check_call_mandate(&presented.grant, gateway, &request, &proof, now.allowing(st.gate.clock().skew_ms), fleet, members, &external) {
                GrantVerdict::Valid => {}
                GrantVerdict::OutOfWindow => break 'held refused(MandateRefusal::OutOfWindow { now_ms: now.ended_ms, valid_until_ms: m.valid_until_ms }),
                GrantVerdict::NotEntitled => {
                    break 'held unknown(format!(
                        "a call: mandate counts only when its scope is call:{{term}}, its term is one short key segment, and its issuer and holder are the gateway that sent it ({gateway}); this one is issued by {} and held by {}",
                        m.established_by.as_str(),
                        m.holder.as_str()
                    ));
                }
                other => break 'held unknown(format!("call mandate not established: {}", why_not(&other, gateway))),
            }
            // It enumerates the one operation of its call, and nothing else.
            if m.operations.len() != 1 || !m.permits(&mandate_operation(operation, resource)) {
                break 'held refused(MandateRefusal::NotEnumerated { operation: mandate_operation(operation, resource) });
            }
            // 2. The window, before the read: from here the feeder reads this scope's key when it changes.
            if !st.keep_call_window(&m.established_by, &m.scope, m.valid_until_ms) {
                tally.windows_refused += 1;
                break 'held unknown(format!(
                    "this node holds as many call: windows as it keeps ({MAX_CALL_WINDOWS} in all, {MAX_CALL_WINDOWS_PER_GATEWAY} for one gateway)"
                ));
            }
            if let Some(w) = st.call_windows.get_mut(&(m.established_by.clone(), m.scope.clone())) {
                w.tag = Some(tag);
            }
            #[cfg(test)]
            call_hooks::fire(self, call_hooks::Stage::BeforeLocalRead);
            // 3. This node's own copy, read under the hold.
            #[cfg(test)]
            self.call_kv_reads.fetch_add(1, std::sync::atomic::Ordering::Relaxed);
            let (local, at_revocation) = (read_local(&key).flatten(), read_local(&revocation_key));
            #[cfg(test)]
            call_hooks::fire(self, call_hooks::Stage::AfterLocalRead);
            // 4. The carried checkpoint is offered — it was checked above to be for this mandate's own authority and
            // scope — and then the KV's copy is taken, verified against its key and that gateway's signature.
            if !st.revocations.holds(&carried.checkpoint.authority, &carried.checkpoint.scope, carried.checkpoint.seq) {
                let (policy, clock) = (st.gate.freshness(), st.gate.clock());
                let _ = st.revocations.offer(carried, &policy, clock, now, fleet, members, &external);
            }
            st.take_kv_copy(&m.established_by, &m.scope, local.as_deref(), now, fleet, members, &external, &mut tally);
            st.take_kv_revocation(&m.established_by, &m.scope, at_revocation.iter().flatten().next().map(|b| &**b), now, fleet, members, &external, &mut tally);
            // 5. Judged as a grant's term is: no freshness, the window bounds its life. A revoked term is refused by name.
            match st.revocations.grant_standing(&m.established_by, &m.scope, &m.term) {
                RevocationStanding::NotRevoked if at_revocation.is_some() => unknown(CALL_BARRED.into()),
                RevocationStanding::NotRevoked => {
                    // The caller registers the work at once (`assess_call_slot`'s `begin`): this node saw the call.
                    if let Some(w) = st.call_windows.get_mut(&(m.established_by.clone(), m.scope.clone()))
                        && !w.registered
                    {
                        // #956: the first registration's mark — read before the work begins, so before its stop record.
                        w.stops_at_registration = self.stops_pushed.load(std::sync::atomic::Ordering::SeqCst);
                        w.registered = true;
                    }
                    Assessment {
                    binding: Some(
                        MandateBinding::established(m.holder.clone(), m.term.clone(), m.scope.clone(), m.epoch)
                            .with_facts(Some(digest_hex.clone()), None),
                    ),
                    valid_until_ms: Some(m.valid_until_ms),
                    }
                }
                RevocationStanding::Revoked => refused(MandateRefusal::Revoked { term: m.term.as_str().to_string() }),
                _ => unknown("the call's checkpoint did not verify at this node".into()),
            }
        };
        self.note_calls(&tally);
        assessment
    }

    /// The clock model's skew *s*, ms — what D-5's retention floor counts twice (identity-and-lifecycle I4).
    pub(crate) fn skew_ms(&self) -> u64 {
        self.state.lock().unwrap_or_else(|e| e.into_inner()).gate.clock().skew_ms
    }

    /// Install a later epoch at the protected resource. Never goes backwards.
    pub fn install_epoch(&self, epoch: u64) -> bool {
        self.state.lock().unwrap_or_else(|e| e.into_inner()).gate.install_epoch(epoch)
    }

    /// **Assess one call.** `presented` is `params._meta.mandate`, if any; `caller` is the principal
    /// the auth layer resolved. `arguments_digest` is the one form the caller computed; a door that holds the
    /// arguments calls [`assess_arguments`](Self::assess_arguments), which computes the RFC 8785 digest itself and
    /// refuses an integer no digest binds. This one trusts the digest it is given: pass it [`arguments_digest`]'s.
    #[allow(clippy::too_many_arguments)]
    pub fn assess(
        &self,
        caller: &str,
        operation: &str,
        resource: &str,
        arguments_digest: &[u8; 32],
        presented: Option<&PresentedMandate>,
        now: impl Into<Moment>,
        fleet: Option<sig::FleetId>,
        members: &impl MemberKeySource,
    ) -> Assessment {
        let now = now.into();
        self.assess_digest(caller, operation, resource, arguments_digest, false, presented, now, fleet, members)
    }

    /// **Assess one call from its arguments** (identity-and-lifecycle I3, §9 O1): the binding and the possession proof
    /// are checked against the RFC 8785 digest ([`arguments_digest`]). Arguments holding an integer outside ±(2^53 − 1)
    /// are refused by name ([`MandateRefusal::UnsafeInteger`]) when a mandate is presented, since no digest binds them
    /// exactly.
    #[allow(clippy::too_many_arguments)]
    pub fn assess_arguments(
        &self,
        caller: &str,
        operation: &str,
        resource: &str,
        arguments: &serde_json::Value,
        presented: Option<&PresentedMandate>,
        now: impl Into<Moment>,
        fleet: Option<sig::FleetId>,
        members: &impl MemberKeySource,
    ) -> Assessment {
        let now = now.into();
        let unsafe_integer = super::client_sig::holds_unsafe_integer(arguments);
        self.assess_digest(caller, operation, resource, &arguments_digest(arguments), unsafe_integer, presented, now, fleet, members)
    }

    #[allow(clippy::too_many_arguments)]
    fn assess_digest(
        &self,
        caller: &str,
        operation: &str,
        resource: &str,
        digest: &[u8; 32],
        unsafe_integer: bool,
        presented: Option<&PresentedMandate>,
        now: Moment,
        fleet: Option<sig::FleetId>,
        members: &impl MemberKeySource,
    ) -> Assessment {
        let Some(p) = presented else { return Assessment { binding: None, valid_until_ms: None } };
        let m = &p.grant.mandate;
        let digest_hex = hex32(&m.digest());
        // An unknown standing names the mandate it could not establish, as a refusal does (adopter-surface X3, second
        // PR): the record of a revoked grant's call then carries the grant's hash, not only the rule it failed.
        let unknown = |why: String| Assessment {
            binding: Some(
                MandateBinding::unknown(m.holder.clone(), m.term.clone(), m.scope.clone(), m.epoch, why)
                    .with_facts(Some(digest_hex.clone()), m.grant_binding().and_then(|b| b.policy_revision)),
            ),
            valid_until_ms: Some(m.valid_until_ms),
        };
        let refused = |r: MandateRefusal| Assessment {
            binding: Some(
                MandateBinding::refused(m.holder.clone(), m.term.clone(), m.scope.clone(), m.epoch, r)
                    .with_facts(Some(digest_hex.clone()), m.grant_binding().and_then(|b| b.policy_revision)),
            ),
            valid_until_ms: Some(m.valid_until_ms),
        };

        let Some(fleet) = fleet else { return unknown(NO_FLEET.into()) };
        // Identity-and-lifecycle I4 (D-1, N3): a `call:` mandate is a gateway's cancellation handle, assessed only in
        // the envelope's second slot (`assess_call`). In this one it establishes nothing, whoever presents it — a
        // client replaying a gateway's `call:` mandate as its own gains nothing, and no rule's `requires_mandate`
        // is met by one.
        if m.is_call() {
            return unknown("a call: mandate is not a caller's".into());
        }
        if m.holder.as_str() != caller {
            return unknown(format!("the grant's holder {} is not the caller {caller}", m.holder.as_str()));
        }
        let Ok(proof) = sig::Signature::from_base64(&p.possession) else {
            return unknown("the possession proof is not a signature in the form a record carries".into());
        };
        // Identity-and-lifecycle I3 (§9 O1): no digest binds an integer past ±(2^53 − 1) exactly.
        if unsafe_integer {
            return refused(MandateRefusal::UnsafeInteger);
        }
        // Adopter-surface X3: a grant's arguments binding is checked first, so a grant presented for other arguments
        // is refused **by name** rather than as a possession mismatch (the proof covers this call's digest, which the
        // bound one is not). Refusing on an as-yet-unverified binding is fail-closed: nothing is granted by it.
        let grant_binding = m.grant_binding();
        if let Some(b) = &grant_binding
            && b.arguments_digest != hex32(digest)
        {
            let (bound, presented) = (b.arguments_digest.clone(), hex32(digest));
            return refused(MandateRefusal::BoundToOtherArguments { bound, presented });
        }

        let external = self.external.read().clone();
        let mut st = self.state.lock().unwrap_or_else(|e| e.into_inner());
        let st = &mut *st;
        match st.verifier.check(&p.grant, &possession_request(operation, resource, digest), Some(&proof), now.allowing(st.gate.clock().skew_ms), fleet, members, &external) {
            GrantVerdict::Valid => {}
            GrantVerdict::Superseded { held } => return refused(MandateRefusal::Superseded { installed: held, presented: m.epoch }),
            GrantVerdict::OutOfWindow => return refused(MandateRefusal::OutOfWindow { now_ms: now.ended_ms, valid_until_ms: m.valid_until_ms }),
            other => return unknown(format!("grant not established: {}", why_not(&other, m.established_by.as_str()))),
        }

        // Adopter-surface X3: a grant is one appointment for one call. Its scope is its own, so the resource gate's
        // epoch rule does not apply to it; what does: the binding its issuer signed (the arguments digest, the policy
        // revision — the latter checked by the preflight once the decision's revision is known), the window, and the
        // revocation standing of its term under the gate's freshness rule.
        if let Some(binding) = grant_binding {
            if !m.permits(&mandate_operation(operation, resource)) {
                return refused(MandateRefusal::NotEnumerated { operation: mandate_operation(operation, resource) });
            }
            // A grant's standing is its issuer's checkpoint for the grant's scope, not the gate's freshness: the
            // grant's own window bounds its life (#673's review, finding 1).
            return match st.revocations.grant_standing(&m.established_by, &m.scope, &m.term) {
                RevocationStanding::NotRevoked => Assessment {
                    binding: Some(
                        MandateBinding::established(m.holder.clone(), m.term.clone(), m.scope.clone(), m.epoch)
                            .with_facts(Some(digest_hex.clone()), binding.policy_revision),
                    ),
                    valid_until_ms: Some(m.valid_until_ms),
                },
                RevocationStanding::Revoked => refused(MandateRefusal::Revoked { term: m.term.as_str().to_string() }),
                RevocationStanding::Unknown => unknown("the grant's issuer's checkpoint has not reached this verifier".into()),
            };
        }

        let work = AuthorizedWork::new(mandate_operation(operation, resource), Some(m.clone()), u64::MAX);
        match st.gate.check(&work, &st.revocations, now) {
            Ok(()) => Assessment {
                binding: Some(
                    MandateBinding::established(m.holder.clone(), m.term.clone(), m.scope.clone(), m.epoch)
                        .with_facts(Some(digest_hex.clone()), None),
                ),
                valid_until_ms: Some(m.valid_until_ms),
            },
            Err(ExecutionDenial::Refused(r)) => refused(r),
            Err(ExecutionDenial::WorkExpired) => {
                refused(MandateRefusal::OutOfWindow { now_ms: now.ended_ms, valid_until_ms: m.valid_until_ms })
            }
            Err(ExecutionDenial::Revoked) => refused(MandateRefusal::Revoked { term: m.term.as_str().to_string() }),
            Err(ExecutionDenial::RevocationUnknown) => {
                unknown("revocation standing unknown: no fresh checkpoint".into())
            }
            Err(ExecutionDenial::NoMandate) => Assessment { binding: None, valid_until_ms: None },
        }
    }
}

/// Test hooks inside [`ExecutionAuthority::assess_call`]'s hold (identity-and-lifecycle I4, N2), so a test can land
/// a revoking checkpoint between the window's insert and the local read, or just after the read.
#[cfg(test)]
pub(crate) mod call_hooks {
    use std::sync::Arc;

    #[derive(Clone, Copy, Debug, PartialEq, Eq)]
    pub(crate) enum Stage {
        /// The window is inserted; the local copy is not yet read.
        BeforeLocalRead,
        /// The local copy has been read; nothing is offered yet.
        AfterLocalRead,
        /// In a cancelled work guard's drop: its stop record is kept, its registration not yet removed (#816's review).
        StopRecordedBeforeRemoval,
        /// In any work guard's drop, before it reads whether it was cancelled (#816's confirm round, R1).
        BeforeEndingCheck,
    }

    pub(crate) type Hook = Arc<dyn Fn(Stage) + Send + Sync>;

    /// Per authority (by address), until removed.
    pub(crate) static HOOKS: std::sync::LazyLock<papaya::HashMap<usize, Hook>> = std::sync::LazyLock::new(papaya::HashMap::new);

    pub(crate) fn key(authority: &super::ExecutionAuthority) -> usize {
        authority as *const super::ExecutionAuthority as usize
    }

    pub(super) fn fire(authority: &super::ExecutionAuthority, stage: Stage) {
        let hook = HOOKS.pin().get(&key(authority)).cloned();
        if let Some(hook) = hook {
            hook(stage);
        }
    }
}

#[cfg(test)]
pub(crate) mod tests {
    use super::*;
    use crate::mandate::test_sign::FLEET;
    use crate::knowledge::issuer::MemberKeys;
    use crate::knowledge::IssuerId;
    use crate::mandate::authority::{
        ClockModel, FreshnessPolicy, ResourceTier, RevocationCheckpoint,
    };
    use crate::mandate::grant::{EntitlementTable};
    use crate::agent::action_evaluator::MandateState;
    use crate::mandate::{Mandate, PrincipalId, ResourceAuthority, TermId};
    use crate::node_id::NodeId;
    use ed25519_dalek::SigningKey;
    use std::collections::HashMap;

    pub(crate) const CALLER: &str = "token:gw/agent-1";
    pub(crate) const OP: &str = "skill.invoke";
    pub(crate) const RES: &str = "skill:depot/dispatch@127.0.0.1:9";

    pub(crate) fn keys() -> (SigningKey, SigningKey) {
        (SigningKey::from_bytes(&[41u8; 32]), SigningKey::from_bytes(&[42u8; 32]))
    }

    pub(crate) fn external(authority: &SigningKey, holder: &SigningKey) -> TrustedExternalIssuers {
        let mut e = TrustedExternalIssuers::new();
        e.trust(IssuerId::new("operator:acme").unwrap(), authority.verifying_key().to_bytes()).unwrap();
        e.trust(IssuerId::new(CALLER).unwrap(), holder.verifying_key().to_bytes()).unwrap();
        e
    }

    pub(crate) fn authority(authority_key: &SigningKey, holder: &SigningKey) -> ExecutionAuthority {
        let mut t = EntitlementTable::new();
        t.entitle("depot", PrincipalId::new("operator:acme").unwrap());
        let gate = ExecutionGate::strict(
            ResourceAuthority::new("depot", 1),
            ResourceTier::Serialised,
            ClockModel { skew_ms: 100 },
            FreshnessPolicy { freshness_ms: 60_000, interval_ms: 20_000, delivery_ms: 5_000 },
        )
        .unwrap();
        ExecutionAuthority::new(gate, GrantVerifier::new(t), external(authority_key, holder))
    }

    /// **What begins may begin by the skew early, and no more**: a grant is honoured at a provider whose clock is 50 ms behind its issuer's, as soon as
    /// it arrives. Its end is not moved by that. For a mandate and for a grant made for one call. Seen failing with no allowance.
    #[test]
    fn a_fresh_mandate_is_honoured_by_a_clock_that_is_a_little_behind() {
        const T: u64 = 10_000;
        let (key, holder) = keys();
        for scope in ["depot", "grant:r1"] {
            let mut table = EntitlementTable::new();
            table.entitle(scope, PrincipalId::new("operator:acme").unwrap());
            let gate = ExecutionGate::strict(ResourceAuthority::new("depot", 1), ResourceTier::Serialised, ClockModel { skew_ms: 100 }, FreshnessPolicy { freshness_ms: 60_000, interval_ms: 20_000, delivery_ms: 5_000 }).unwrap();
            let p = ExecutionAuthority::new(gate, GrantVerifier::new(table), external(&key, &holder));
            let digest = arguments_digest(&serde_json::json!({}));
            let mut m = Mandate { scope: scope.into(), valid_from_ms: T, ..mandate(1, T + 1_000) };
            if scope != "depot" {
                (m.term, m.operations) = (TermId::new("r1").unwrap(), Mandate::grant_operations_on(mandate_operation(OP, RES), &crate::agent::action_evaluator::hex32(&digest), None, RES));
            }
            let first = RevocationCheckpoint { authority: m.established_by.clone(), scope: scope.into(), seq: 1, issued_at_ms: T, revoked: Default::default() };
            let members = HashMap::<NodeId, MemberKeys>::new();
            let _ = p.offer_checkpoint(&crate::mandate::test_sign::checkpoint(&key, first, FLEET), T, Some(FLEET), &members);
            let proof = crate::mandate::test_sign::possession(&holder, &m, &possession_request(OP, RES, &digest), FLEET);
            let presented = PresentedMandate::new(crate::mandate::test_sign::grant(&key, m, FLEET), &proof);
            let counts = |now: u64| matches!(p.assess(CALLER, OP, RES, &digest, Some(&presented), now, Some(FLEET), &members).binding.unwrap().state, MandateState::Established);
            assert_eq!([T - 101, T - 100, T - 50, T, T + 1_000, T + 1_001].map(counts), [false, true, true, true, true, false], "{scope}");
        }
    }

    /// **A clock that is wrong for a moment takes no memory with it**: a grant used once stays used, after a sweep by a clock that was a day ahead.
    /// Seen failing with the claims dropped by the time that decides ends.
    #[test]
    fn a_used_grant_stays_used_after_a_moment_a_day_ahead() {
        const T: u64 = 1_800_000_000_000;
        const DAY: u64 = 86_400_000;
        let (key, holder) = keys();
        let p = authority(&key, &holder);
        let clock = mycelium_core::decision_clock::DecisionClock::new(T);
        let claim = || p.claim_grant_use(CALLER, "grant:r1", "r1", "provider", T + 60_000);
        assert!(claim());
        p.sweep(clock.at(T + DAY));
        p.sweep(clock.at(T + 1));
        assert!(!claim(), "the use was forgotten in that moment");
        p.sweep(clock.at(T + 60_001));
        assert!(claim(), "and is, when the grant has ended");
    }

    /// **Work whose right ends stops within the bound its class declares**, whatever the moment between two sweeps at which the right ends, and
    /// whether it is revoked or runs out. For two classes, whose bounds are far apart: the one that is swept seldom takes longer than the other's
    /// bound, so neither bound holds for both. On a paused clock, as the node's own loop sweeps: a machine that stands still changes nothing here.
    /// The work takes all the time it declared to stop and to confirm it. Seen failing with the loop waiting two intervals instead of one.
    #[tokio::test(start_paused = true)]
    async fn work_stops_within_its_own_classs_bound_and_not_within_anothers() {
        use crate::mandate::authority::{drain_report, Continuation, DrainBound, StopContract};
        use std::sync::Arc;
        const SKEW: u64 = 10;
        const TO_STOP: u64 = 50;
        const TO_CONFIRM: u64 = 50;
        let (key, holder) = keys();
        let mut classes = Vec::new();
        for freshness in [
            FreshnessPolicy { freshness_ms: 2_000, interval_ms: 1_000, delivery_ms: 500 },
            FreshnessPolicy { freshness_ms: 40_000, interval_ms: 20_000, delivery_ms: 5_000 },
        ] {
            let (mut longest, mut bound) = (0, 0);
            for (revoked, phase) in (0..40u64).flat_map(|n| [(true, n), (false, n)]) {
                let began = tokio::time::Instant::now();
                let now = move || 1_000_000 + began.elapsed().as_millis() as u64;
                let mut table = EntitlementTable::new();
                table.entitle("depot", PrincipalId::new("operator:acme").unwrap());
                let clock = ClockModel { skew_ms: SKEW };
                let gate = ExecutionGate::strict(ResourceAuthority::new("depot", 1), ResourceTier::Serialised, clock, freshness).unwrap();
                let p = Arc::new(ExecutionAuthority::new(gate, GrantVerifier::new(table), external(&key, &holder)));
                let every = p.sweep_interval_ms();
                let class = StopContract {
                    continuation: Continuation::ReauthorizeAt { interval_ms: every },
                    cancellation_latency_ms: Some(TO_STOP),
                    confirmation_latency_ms: Some(TO_CONFIRM),
                };
                let DrainBound::Bounded(ms) = class.drain_bound(clock, 0) else { panic!("this class has a bound") };
                bound = ms;
                let said = |seq, terms: &[&str]| {
                    let c = RevocationCheckpoint {
                        authority: PrincipalId::new("operator:acme").unwrap(),
                        scope: "depot".into(),
                        seq,
                        issued_at_ms: now(),
                        revoked: terms.iter().map(|t| TermId::new(t).unwrap()).collect(),
                    };
                    let members = HashMap::<NodeId, MemberKeys>::new();
                    p.offer_checkpoint(&crate::mandate::test_sign::checkpoint(&key, c, FLEET), now(), Some(FLEET), &members)
                };
                assert_eq!(said(1, &[]), crate::mandate::authority::CheckpointOffer::Accepted);
                // The right ends somewhere in the fourth or the fifth interval, `phase` twentieths in: over two, so that a loop that skips
                // every other sweep is found out.
                let ends = now() + 3 * every + phase * every / 20 + 1;
                let m = mandate(1, if revoked { ends + 600_000 } else { ends });
                let guard = p.begin(AuthorizedWork::new(mandate_operation(OP, RES), Some(m), u64::MAX), Arc::new(now));
                let work = tokio::spawn(async move {
                    tokio::time::sleep(std::time::Duration::from_millis(0)).await;
                    guard.stop_asked().await;
                    tokio::time::sleep(std::time::Duration::from_millis(TO_STOP)).await;
                    guard.cancelled().await;
                    tokio::time::sleep(std::time::Duration::from_millis(TO_CONFIRM)).await;
                });
                let sweeper = tokio::spawn({ let p = Arc::clone(&p); async move { p.keep_sweeping(now).await } });
                tokio::time::sleep(std::time::Duration::from_millis(ends - now())).await;
                assert_eq!((p.running_count(), p.stop_records().len()), (1, 0), "it runs while its right does");
                if revoked {
                    assert_eq!(said(2, &["t1"]), crate::mandate::authority::CheckpointOffer::Accepted);
                }
                tokio::time::timeout(std::time::Duration::from_secs(60), work).await.expect("the work was stopped").unwrap();
                sweeper.abort();
                let report = drain_report(ends, &[], &p.stop_records());
                let took = report.t_drain_confirmed_ms.expect("a confirmed stop");
                assert!(took <= bound, "swept every {every} ms, revoked {revoked}, phase {phase}: stopped after {took} ms, the bound is {bound} ms");
                longest = longest.max(took);
            }
            classes.push((longest, bound));
        }
        let [(_, often), (seldom, _)] = classes[..] else { panic!("two classes") };
        assert!(seldom > often, "the class that is swept seldom took {seldom} ms at most, within the other's bound of {often} ms");
    }

    pub(crate) fn mandate(epoch: u64, until: u64) -> Mandate {
        Mandate {
            holder: PrincipalId::new(CALLER).unwrap(),
            established_by: PrincipalId::new("operator:acme").unwrap(),
            purpose: "dispatch".into(),
            scope: "depot".into(),
            operations: vec![mandate_operation(OP, RES)],
            epoch,
            term: TermId::new("t1").unwrap(),
            valid_from_ms: 0,
            valid_until_ms: until,
        }
    }

    /// **A grant answers only the key its own term and holder name** (#819). The genuine node and client grants
    /// answer their keys; another term, another scope, a non-grant scope, another holder, the raw client principal in
    /// place of its hex, and a term holding `/` (which would let two grants share a key) do not. Seen failing first
    /// with the `/` rule removed: the `node:x` grant with term `y/r1` answered `grant/node:x/y/r1`.
    #[test]
    fn a_grant_answers_only_the_key_its_term_and_holder_name() {
        let grant = |holder: &str, term: &str, scope: &str| Mandate {
            holder: PrincipalId::new(holder).unwrap(),
            scope: scope.into(),
            term: TermId::new(term).unwrap(),
            ..mandate(1, 10)
        };
        let client = "token:fleet/forecaster";
        let hex = grant_holder_segment(client);
        assert!(grant_answers_key(&grant("node:127.0.0.1:9", "r1", "grant:r1"), "grant/node:127.0.0.1:9/r1"));
        assert!(grant_answers_key(&grant(client, "r1", "grant:r1"), &format!("grant/{hex}/r1")));
        for (g, base) in [
            (grant("node:127.0.0.1:9", "r2", "grant:r2"), "grant/node:127.0.0.1:9/r1".to_string()),
            (grant("node:127.0.0.1:9", "r1", "grant:r2"), "grant/node:127.0.0.1:9/r1".to_string()),
            (grant("node:127.0.0.1:9", "r1", "call:r1"), "grant/node:127.0.0.1:9/r1".to_string()),
            (grant("node:127.0.0.1:8", "r1", "grant:r1"), "grant/node:127.0.0.1:9/r1".to_string()),
            (grant(client, "r1", "grant:r1"), format!("grant/{client}/r1")),
            (grant("node:x", "y/r1", "grant:y/r1"), "grant/node:x/y/r1".to_string()),
        ] {
            assert!(!grant_answers_key(&g, &base), "ANSWERED: holder {} term {} scope {} at {base}", g.holder.as_str(), g.term.as_str(), g.scope);
        }
    }

    pub(crate) fn present(authority: &SigningKey, holder: &SigningKey, m: Mandate, digest: &[u8; 32]) -> PresentedMandate {
        let grant = crate::mandate::test_sign::grant(authority, m, FLEET);
        let proof = crate::mandate::test_sign::possession(holder, &grant.mandate, &possession_request(OP, RES, digest), FLEET);
        PresentedMandate::new(grant, &proof)
    }

    pub(crate) fn checkpoint(authority: &SigningKey, seq: u64, at: u64, revoked: &[&str]) -> SignedRevocationCheckpoint {
        let c = RevocationCheckpoint {
            authority: PrincipalId::new("operator:acme").unwrap(),
            scope: "depot".into(),
            seq,
            issued_at_ms: at,
            revoked: revoked.iter().map(|t| TermId::new(t).unwrap()).collect(),
        };
        crate::mandate::test_sign::checkpoint(authority, c, FLEET)
    }

    fn none() -> HashMap<NodeId, MemberKeys> {
        HashMap::new()
    }

    /// **A node in no fleet establishes nothing**: without `[tls]` it has no fleet's id, so a grant is not established and says
    /// why, and a checkpoint is refused, though the authority's key is trusted and both were signed for some fleet.
    #[test]
    fn a_node_in_no_fleet_establishes_no_mandate() {
        const GATEWAY: &str = "node:127.0.0.1:7100";
        let members_of = |gateway: &str, key: &SigningKey| {
            let node: crate::node_id::NodeId = gateway.strip_prefix("node:").unwrap().parse().unwrap();
            std::collections::HashMap::from([(node, crate::knowledge::issuer::MemberKeys { retained: vec![key.verifying_key().to_bytes()], ..Default::default() })])
        };
        let (ak, hk) = keys();
        let auth = authority(&ak, &hk);
        let presented = present(&ak, &hk, mandate(1, 50_000), &DIGEST);
        let first = checkpoint(&ak, 1, 1_000, &[]);
        assert_eq!(auth.offer_checkpoint(&first, 1_000, None, &none()), CheckpointOffer::Unverifiable(UnverifiableReason::NoFleet));
        let state = |fleet| {
            let _ = auth.offer_checkpoint(&first, 1_000, Some(FLEET), &none());
            auth.assess(CALLER, OP, RES, &DIGEST, Some(&presented), 2_000, fleet, &none()).binding.unwrap().state
        };
        assert_eq!(state(Some(FLEET)), MandateState::Established);
        assert!(matches!(state(None), MandateState::Unknown(why) if why.contains("in no fleet")));

        // Nor a `call:` mandate, nor the hold a cancel-forward asks for.
        let call = call_mint::mint((&ak, FLEET), GATEWAY, "c1", OP, RES, &serde_json::json!({}), 1_000, 60_000);
        let members = members_of(GATEWAY, &ak);
        let assessed = |fleet| auth.assess_call(GATEWAY, OP, RES, &serde_json::json!({}), &call, 2_000, fleet, &members, |_| None).binding.unwrap().state;
        assert!(matches!(assessed(None), MandateState::Unknown(why) if why.contains("in no fleet")));
        let revoking = call_mint::checkpoint((&ak, FLEET), GATEWAY, "call:c1", 2, 2_500, &["c1"]);
        let hold = |fleet| auth.hold_call_revocation(&PrincipalId::new(GATEWAY).unwrap(), &revoking, 2_600, fleet, &members);
        assert_eq!(hold(None), CallRevocationHeld::NotVerified);
        assert_eq!(assessed(Some(FLEET)), MandateState::Established, "the control, in its fleet");
        assert!(matches!(hold(Some(FLEET)), CallRevocationHeld::Held { .. }));
    }

    fn state(a: &Assessment) -> Option<MandateState> {
        a.binding.as_ref().map(|b| b.state.clone())
    }

    const DIGEST: [u8; 32] = [7u8; 32];

    #[test]
    fn no_presentation_binds_nothing() {
        let (ak, hk) = keys();
        let a = authority(&ak, &hk).assess(CALLER, OP, RES, &DIGEST, None, 1_000, Some(FLEET), &none());
        assert_eq!(a, Assessment { binding: None, valid_until_ms: None });
    }

    /// A valid grant, possessed for this call, with a fresh revocation view: **established**.
    #[test]
    fn a_valid_presented_grant_is_established() {
        let (ak, hk) = keys();
        let auth = authority(&ak, &hk);
        auth.offer_checkpoint(&checkpoint(&ak, 1, 1_000, &[]), 1_000, Some(FLEET), &none());
        let a = auth.assess(CALLER, OP, RES, &DIGEST, Some(&present(&ak, &hk, mandate(1, 50_000), &DIGEST)), 2_000, Some(FLEET), &none());
        assert_eq!(state(&a), Some(MandateState::Established));
        assert_eq!(a.valid_until_ms, Some(50_000));
    }

    /// An authority whose shared set trusts nothing by configuration — the holder's key arrives as a client key.
    fn client_authority(ak: &SigningKey) -> ExecutionAuthority {
        let auth = authority(ak, &SigningKey::from_bytes(&[99u8; 32]));
        let set = auth.external_issuers();
        set.untrust(&IssuerId::new(CALLER).unwrap());
        auth
    }

    /// **A client key proves possession, and nothing else** (identity-and-lifecycle I1; #743's review, items 3 and 4).
    /// The holder's key fed as a client key establishes its grant; a second issuance supersedes it, and a proof by the
    /// old key is refused at the authority — **whatever order the feeds arrive in** (an older issuance fed after the
    /// newer is not written back). The same key fed as a client key for the grant's *authority* signs no checkpoint
    /// and establishes no grant: a client is never an issuer. Seen failing first, one build per plant: the set's
    /// replacement ignoring issuance (*SUPERSEDED*: the old key, fed last, verified), and `verify_record_by` reading
    /// client keys (*ISSUER*: the client-signed checkpoint was accepted).
    #[test]
    fn a_client_key_proves_possession_only_and_a_superseded_one_never_returns() {
        let (ak, old) = keys();
        let new = SigningKey::from_bytes(&[77u8; 32]);
        let auth = client_authority(&ak);
        let set = auth.external_issuers();
        let holder = IssuerId::new(CALLER).unwrap();
        auth.offer_checkpoint(&checkpoint(&ak, 1, 1_000, &[]), 1_000, Some(FLEET), &none());
        set.set_client_key(holder.clone(), 10, old.verifying_key().to_bytes()).unwrap();
        let a = auth.assess(CALLER, OP, RES, &DIGEST, Some(&present(&ak, &old, mandate(1, 50_000), &DIGEST)), 2_000, Some(FLEET), &none());
        assert_eq!(state(&a), Some(MandateState::Established), "the client key proves possession");
        // The newer issuance, then the older fed late (a feed that read the marks before the fold raised them).
        set.set_client_key(holder.clone(), 20, new.verifying_key().to_bytes()).unwrap();
        set.set_client_key(holder, 10, old.verifying_key().to_bytes()).unwrap();
        let by_old = auth.assess(CALLER, OP, RES, &DIGEST, Some(&present(&ak, &old, mandate(1, 50_000), &DIGEST)), 2_000, Some(FLEET), &none());
        let by_new = auth.assess(CALLER, OP, RES, &DIGEST, Some(&present(&ak, &new, mandate(1, 50_000), &DIGEST)), 2_000, Some(FLEET), &none());
        assert!(matches!(state(&by_old), Some(MandateState::Unknown(_))), "SUPERSEDED: a proof by the superseded key: {by_old:?}");
        assert_eq!(state(&by_new), Some(MandateState::Established));

        // A client key for the authority's own id: no checkpoint, no grant.
        let rogue = SigningKey::from_bytes(&[78u8; 32]);
        let auth = client_authority(&ak);
        let set = auth.external_issuers();
        set.untrust(&IssuerId::new("operator:acme").unwrap());
        set.set_client_key(IssuerId::new("operator:acme").unwrap(), 1, rogue.verifying_key().to_bytes()).unwrap();
        set.set_client_key(IssuerId::new(CALLER).unwrap(), 1, old.verifying_key().to_bytes()).unwrap();
        let offered = auth.offer_checkpoint(&checkpoint(&rogue, 1, 1_000, &[]), 1_000, Some(FLEET), &none());
        assert!(!matches!(offered, CheckpointOffer::Accepted), "ISSUER: a client key signed a mandate authority's checkpoint: {offered:?}");
        let a = auth.assess(CALLER, OP, RES, &DIGEST, Some(&present(&rogue, &old, mandate(1, 50_000), &DIGEST)), 2_000, Some(FLEET), &none());
        assert!(matches!(state(&a), Some(MandateState::Unknown(_))), "ISSUER: a client key established a grant as its authority: {a:?}");
    }

    /// **The holder must be the caller.** Someone else's grant is not established for you.
    #[test]
    fn a_grant_held_by_someone_else_is_not_established() {
        let (ak, hk) = keys();
        let auth = authority(&ak, &hk);
        auth.offer_checkpoint(&checkpoint(&ak, 1, 1_000, &[]), 1_000, Some(FLEET), &none());
        let a = auth.assess("token:gw/impostor", OP, RES, &DIGEST, Some(&present(&ak, &hk, mandate(1, 50_000), &DIGEST)), 2_000, Some(FLEET), &none());
        assert!(matches!(state(&a), Some(MandateState::Unknown(_))));
    }

    /// **Possession is bound to this call.** A proof made for different arguments does not carry.
    #[test]
    fn a_proof_for_other_arguments_does_not_carry() {
        let (ak, hk) = keys();
        let auth = authority(&ak, &hk);
        auth.offer_checkpoint(&checkpoint(&ak, 1, 1_000, &[]), 1_000, Some(FLEET), &none());
        let p = present(&ak, &hk, mandate(1, 50_000), &[9u8; 32]);
        let a = auth.assess(CALLER, OP, RES, &DIGEST, Some(&p), 2_000, Some(FLEET), &none());
        assert!(matches!(state(&a), Some(MandateState::Unknown(_))));
    }

    /// Without a fresh revocation checkpoint, authority is not established — silence is not "not revoked".
    #[test]
    fn no_fresh_revocation_view_is_not_established() {
        let (ak, hk) = keys();
        let a = authority(&ak, &hk).assess(CALLER, OP, RES, &DIGEST, Some(&present(&ak, &hk, mandate(1, 50_000), &DIGEST)), 2_000, Some(FLEET), &none());
        assert!(matches!(state(&a), Some(MandateState::Unknown(_))));
    }

    /// A superseded appointment is **refused**, not merely unknown — and names the epochs.
    #[test]
    fn a_superseded_appointment_is_refused() {
        let (ak, hk) = keys();
        let auth = authority(&ak, &hk);
        auth.offer_checkpoint(&checkpoint(&ak, 1, 1_000, &[]), 1_000, Some(FLEET), &none());
        assert!(auth.install_epoch(2));
        let a = auth.assess(CALLER, OP, RES, &DIGEST, Some(&present(&ak, &hk, mandate(1, 50_000), &DIGEST)), 2_000, Some(FLEET), &none());
        assert!(matches!(state(&a), Some(MandateState::Refused(MandateRefusal::Superseded { .. }))), "{a:?}");
    }

    #[test]
    fn a_revoked_appointment_is_refused_by_name() {
        let (ak, hk) = keys();
        let auth = authority(&ak, &hk);
        auth.offer_checkpoint(&checkpoint(&ak, 1, 1_000, &["t1"]), 1_000, Some(FLEET), &none());
        let a = auth.assess(CALLER, OP, RES, &DIGEST, Some(&present(&ak, &hk, mandate(1, 50_000), &DIGEST)), 2_000, Some(FLEET), &none());
        assert!(matches!(state(&a), Some(MandateState::Refused(MandateRefusal::Revoked { ref term })) if term == "t1"), "{a:?}");
    }

    /// **Who presents a mandate asks to be judged by it**: a call that presents a revoked one is refused also where the rule asks for
    /// none, and the same call without it runs. Seen failing first: it was permitted.
    #[test]
    fn a_revoked_mandate_refuses_a_call_whose_rule_asks_for_none() {
        use crate::agent::action_evaluator::{preflight, ActionEnvelope, ActionEvaluator, ReferenceEvaluator, Rule};
        let (ak, hk) = keys();
        let auth = authority(&ak, &hk);
        let evaluator: std::sync::Arc<dyn ActionEvaluator> = std::sync::Arc::new(
            ReferenceEvaluator::new("rev-1").with_catalogue("cat", "1").map_action(OP, "*").allow(Rule::new("*", OP, "*")),
        );
        let decided = |p: Option<&PresentedMandate>| {
            let mut env = ActionEnvelope::builder(CALLER, NodeId::new("127.0.0.1", 9).unwrap(), OP, RES)
                .mapping(evaluator.mapping(OP, RES)).validity(1_000, 10_000).build();
            env.mandate = auth.assess(CALLER, OP, RES, &DIGEST, p, 2_000, Some(FLEET), &none()).binding;
            preflight(Some(&evaluator), &env, 2_000)
        };
        let presented = present(&ak, &hk, mandate(1, 50_000), &DIGEST);
        auth.offer_checkpoint(&checkpoint(&ak, 1, 1_000, &[]), 1_000, Some(FLEET), &none());
        assert!(decided(Some(&presented)).is_ok(), "in force, it changes nothing");
        auth.offer_checkpoint(&checkpoint(&ak, 2, 1_500, &["t1"]), 1_500, Some(FLEET), &none());
        let refused = decided(Some(&presented)).expect_err("a revoked mandate");
        assert_eq!((refused.reason(), refused.json_rpc_code()), ("action_denied", -32030));
        assert_eq!(refused.error_data()["detail"], "mandate_revoked", "{}", refused.error_data());
        assert!(decided(None).is_ok(), "the same call without the mandate");
    }

    /// **The canonical-arguments vector** the SDKs pin: the gateway's digest of `{"text":"dispatch"}` —
    /// sorted keys, no whitespace, UTF-8 — which a caller must reproduce to sign a possession proof.
    #[test]
    fn arguments_digest_golden_vector() {
        let canonical = serde_json::to_vec(&serde_json::json!({ "text": "dispatch" })).unwrap();
        assert_eq!(canonical, br#"{"text":"dispatch"}"#);
        let hex: String = crate::agent::action_evaluator::arguments_digest(&canonical).iter().map(|b| format!("{b:02x}")).collect();
        assert_eq!(hex, "719121f66b67e12629032511ad5cff8f9b541591eed0fffbe645b9f5e14a7a23");
        // The public function computes the same bytes (closure plan C12).
        let public: String = arguments_digest(&serde_json::json!({ "text": "dispatch" })).iter().map(|b| format!("{b:02x}")).collect();
        assert_eq!(public, hex);
    }

    /// **The golden vector** the SDKs pin: operation, resource before `@`, arguments digest.
    #[test]
    fn possession_request_golden_vector() {
        let digest = [0xabu8; 32];
        let bytes = possession_request("skill.invoke", "skill:depot/dispatch@10.0.0.1:57000", &digest);
        let hex: String = bytes.iter().map(|b| format!("{b:02x}")).collect();
        assert_eq!(
            hex,
            concat!(
                "6d7963656c69756d2e676174657761792f6d616e646174652d726571756573742f31",
                "0c000000", "736b696c6c2e696e766f6b65",
                "14000000", "736b696c6c3a6465706f742f6469737061746368",
                "abababababababababababababababababababababababababababababababab"
            )
        );
    }

    /// **The arguments' digest is RFC 8785, and no other form is accepted**, `serde_json`'s encoding (what a binder
    /// before 2.40.0 used) included. Arguments whose keys the two order differently: a grant bound to the RFC 8785
    /// digest and proved over it is established; one bound to the other form, proved over either, is refused
    /// `BoundToOtherArguments`; one bound to RFC 8785 and proved over the other is a possession mismatch (not
    /// established); a grant presented with other arguments is refused by name; an integer outside ±(2^53 − 1) is
    /// refused by name before any digest is compared.
    #[test]
    fn a_grant_binds_the_jcs_digest_and_a_pre_i3_grant_is_refused() {
        use crate::mandate::grant::GRANT_SCOPE_PREFIX;
        let (authority_key, holder) = keys();
        let mut t = EntitlementTable::new();
        t.entitle_grants(PrincipalId::new("operator:acme").unwrap());
        let gate = ExecutionGate::strict(
            ResourceAuthority::new("depot", 1),
            ResourceTier::Serialised,
            ClockModel { skew_ms: 100 },
            FreshnessPolicy { freshness_ms: 60_000, interval_ms: 20_000, delivery_ms: 5_000 },
        )
        .unwrap();
        let a = ExecutionAuthority::new(gate, GrantVerifier::new(t), external(&authority_key, &holder));
        let members: HashMap<NodeId, MemberKeys> = HashMap::new();
        // Keys where UTF-16 order (RFC 8785) and UTF-8 order (`serde_json`) disagree.
        let args = serde_json::json!({"\u{ff01}": 1, "\u{1F600}": 2});
        let (jcs, legacy) = (arguments_digest(&args), serde_json_digest(&args));
        assert_ne!(jcs, legacy, "the case is one where the two forms differ");
        // A grant bound to `bound` whose possession proof is made over `proved`.
        let grant = |request: &str, bound: &[u8; 32], proved: &[u8; 32]| {
            let m = Mandate {
                holder: PrincipalId::new(CALLER).unwrap(),
                established_by: PrincipalId::new("operator:acme").unwrap(),
                purpose: format!("grant for {request}"),
                scope: format!("{GRANT_SCOPE_PREFIX}{request}"),
                operations: Mandate::grant_operations(mandate_operation(OP, RES), &hex32(bound), None),
                epoch: 1,
                term: TermId::new(request).unwrap(),
                valid_from_ms: 1_000,
                valid_until_ms: 20_000,
            };
            let possession = crate::mandate::test_sign::possession(&holder, &m, &possession_request(OP, RES, proved), FLEET);
            PresentedMandate::new(crate::mandate::test_sign::grant(&authority_key, m, FLEET), &possession)
        };
        for scope in ["grant:new", "grant:old", "grant:bound-old", "grant:proved-old", "grant:other"] {
            let c = RevocationCheckpoint { authority: PrincipalId::new("operator:acme").unwrap(), scope: scope.into(), seq: 1, issued_at_ms: 5_000, revoked: Default::default() };
            let signed = crate::mandate::test_sign::checkpoint(&authority_key, c, FLEET);
            let _ = a.offer_checkpoint(&signed, 5_000, Some(FLEET), &members);
        }
        let new = a.assess_arguments(CALLER, OP, RES, &args, Some(&grant("new", &jcs, &jcs)), 6_000, Some(FLEET), &members);
        assert_eq!(state(&new), Some(MandateState::Established), "{new:?}");
        let bound_elsewhere = |a: &Assessment| matches!(state(a), Some(MandateState::Refused(MandateRefusal::BoundToOtherArguments { .. })));
        // Bound to and proved over the pre-I3 form: refused by name.
        let old = a.assess_arguments(CALLER, OP, RES, &args, Some(&grant("old", &legacy, &legacy)), 6_000, Some(FLEET), &members);
        assert!(bound_elsewhere(&old), "REFUSED: the pre-I3 grant: {old:?}");
        // Bound to the pre-I3 form, proved over RFC 8785: the binding is checked first, so refused by name.
        let bound_old = a.assess_arguments(CALLER, OP, RES, &args, Some(&grant("bound-old", &legacy, &jcs)), 6_000, Some(FLEET), &members);
        assert!(bound_elsewhere(&bound_old), "REFUSED: bound to the pre-I3 form: {bound_old:?}");
        // Bound to RFC 8785, proved over the pre-I3 form: a possession mismatch, not established.
        let proved_old = a.assess_arguments(CALLER, OP, RES, &args, Some(&grant("proved-old", &jcs, &legacy)), 6_000, Some(FLEET), &members);
        assert!(matches!(state(&proved_old), Some(MandateState::Unknown(_))), "REFUSED: a proof over the pre-I3 form: {proved_old:?}");
        let other = serde_json::json!({"tolerance": 0.5});
        let refused = a.assess_arguments(CALLER, OP, RES, &other, Some(&grant("other", &jcs, &jcs)), 6_000, Some(FLEET), &members);
        assert!(matches!(state(&refused), Some(MandateState::Refused(MandateRefusal::BoundToOtherArguments { .. }))), "{refused:?}");
        let big = serde_json::json!({"id": 9_007_199_254_740_993u64});
        let unsafe_int = a.assess_arguments(CALLER, OP, RES, &big, Some(&grant("new", &arguments_digest(&big), &arguments_digest(&big))), 6_000, Some(FLEET), &members);
        assert_eq!(state(&unsafe_int), Some(MandateState::Refused(MandateRefusal::UnsafeInteger)), "UNSAFE: {unsafe_int:?}");
    }

    /// X3: a grant is one appointment for one call. Its binding is read from its signed operations: the matching
    /// digest is established (with the grant's digest and bound revision on the finding), another digest is refused
    /// by name, a revoked term is not established, and the window is read on the clock the caller passes — a grant
    /// past its `valid_until_ms` is out of window however still the HLC stayed. The resource gate's epoch rule does
    /// not apply: two grants at epoch 1 are both established.
    #[test]
    fn a_grant_is_bound_to_its_arguments_and_expires_on_the_wall_clock() {
        use crate::mandate::grant::GRANT_SCOPE_PREFIX;
        let (authority_key, holder) = keys();
        let mut t = EntitlementTable::new();
        t.entitle("depot", PrincipalId::new("operator:acme").unwrap());
        t.entitle_grants(PrincipalId::new("operator:acme").unwrap());
        let gate = ExecutionGate::strict(
            ResourceAuthority::new("depot", 1),
            ResourceTier::Serialised,
            ClockModel { skew_ms: 100 },
            FreshnessPolicy { freshness_ms: 60_000, interval_ms: 20_000, delivery_ms: 5_000 },
        )
        .unwrap();
        let a = ExecutionAuthority::new(gate, GrantVerifier::new(t), external(&authority_key, &holder));
        let members: HashMap<NodeId, MemberKeys> = HashMap::new();
        let digest = [9u8; 32];
        let grant = |request: &str| {
            let m = Mandate {
                holder: PrincipalId::new(CALLER).unwrap(),
                established_by: PrincipalId::new("operator:acme").unwrap(),
                purpose: format!("grant issued by oidc:idp/alice for request {request}"),
                scope: format!("{GRANT_SCOPE_PREFIX}{request}"),
                operations: Mandate::grant_operations(mandate_operation(OP, RES), &super::super::action_evaluator::hex32(&digest), Some("rev-7")),
                epoch: 1,
                term: TermId::new(request).unwrap(),
                valid_from_ms: 1_000,
                valid_until_ms: 20_000,
            };
            let possession = crate::mandate::test_sign::possession(&holder, &m, &possession_request(OP, RES, &digest), FLEET);
            PresentedMandate::new(crate::mandate::test_sign::grant(&authority_key, m, FLEET), &possession)
        };
        // A fresh checkpoint from the issuing authority, so revocation standing is known.
        let checkpoint = |seq: u64, revoked: &[&str], at: u64, scope: &str| {
            let c = RevocationCheckpoint {
                authority: PrincipalId::new("operator:acme").unwrap(),
                scope: scope.into(),
                seq,
                issued_at_ms: at,
                revoked: revoked.iter().map(|t| TermId::new(t).unwrap()).collect(),
            };
            crate::mandate::test_sign::checkpoint(&authority_key, c, FLEET)
        };
        let _ = a.offer_checkpoint(&checkpoint(1, &[], 5_000, "grant:r1"), 5_000, Some(FLEET), &members);
        let _ = a.offer_checkpoint(&checkpoint(1, &[], 5_000, "grant:r2"), 5_000, Some(FLEET), &members);

        let g1 = grant("r1");
        let found = a.assess(CALLER, OP, RES, &digest, Some(&g1), 5_000, Some(FLEET), &members);
        let b = found.binding.expect("a finding");
        assert_eq!(b.state, MandateState::Established, "{b:?}");
        assert_eq!(b.digest.as_deref(), Some(super::super::action_evaluator::hex32(&g1.grant.mandate.digest()).as_str()));
        assert_eq!(b.bound_policy_revision.as_deref(), Some("rev-7"));
        // A second grant at the same epoch, its own appointment.
        let g2 = grant("r2");
        assert_eq!(a.assess(CALLER, OP, RES, &digest, Some(&g2), 5_000, Some(FLEET), &members).binding.unwrap().state, MandateState::Established);
        // Other arguments: refused by name, before anything else.
        let other = [10u8; 32];
        let possession = crate::mandate::test_sign::possession(&holder, &g1.grant.mandate, &possession_request(OP, RES, &other), FLEET);
        let g1_other = PresentedMandate::new(g1.grant.clone(), &possession);
        assert!(matches!(a.assess(CALLER, OP, RES, &other, Some(&g1_other), 5_000, Some(FLEET), &members).binding.unwrap().state,
            MandateState::Refused(MandateRefusal::BoundToOtherArguments { .. })));
        // Past the window on the clock passed in (the HLC is not consulted here at all).
        assert!(matches!(a.assess(CALLER, OP, RES, &digest, Some(&g1), 20_001, Some(FLEET), &members).binding.unwrap().state,
            MandateState::Refused(MandateRefusal::OutOfWindow { .. })));
        // Revoked: refused, by name.
        let _ = a.offer_checkpoint(&checkpoint(2, &["r1"], 6_000, "grant:r1"), 6_000, Some(FLEET), &members);
        assert!(matches!(a.assess(CALLER, OP, RES, &digest, Some(&g1), 6_000, Some(FLEET), &members).binding.unwrap().state,
            MandateState::Refused(MandateRefusal::Revoked { ref term }) if term == "r1"));
        assert_eq!(a.assess(CALLER, OP, RES, &digest, Some(&g2), 6_000, Some(FLEET), &members).binding.unwrap().state, MandateState::Established, "the other grant stands");
    }
}

/// **Test-only: what a gateway mints for one call** (identity-and-lifecycle I4). The gateway's own mint is the next
/// PR's (`gateway_mint_call_mandates`, inside framing); until it lands, the tests mint here with a node key, in the
/// shape `assess_call` verifies: scope `call:{term}`, issuer and holder the gateway, the one operation of the call, a
/// possession proof over the RFC 8785 arguments digest, and the first checkpoint (sequence 1, nothing revoked).
#[cfg(test)]
pub(crate) mod call_mint {
    use super::*;
    use crate::mandate::authority::RevocationCheckpoint;
    use crate::mandate::grant::{CALL_SCOPE_PREFIX};
    use crate::mandate::{Mandate, PrincipalId, TermId};
    use ed25519_dalek::SigningKey;

    /// One call's mandate, before it is signed.
    pub(crate) fn mandate(gateway: &str, term: &str, operation: &str, resource: &str, from_ms: u64, until_ms: u64) -> Mandate {
        Mandate {
            holder: PrincipalId::new(gateway).unwrap(),
            established_by: PrincipalId::new(gateway).unwrap(),
            purpose: format!("call {term} dispatched by {gateway}"),
            scope: format!("{CALL_SCOPE_PREFIX}{term}"),
            operations: vec![mandate_operation(operation, resource)],
            epoch: 1,
            term: TermId::new(term).unwrap(),
            valid_from_ms: from_ms,
            valid_until_ms: until_ms,
        }
    }

    /// A checkpoint of `gateway` for `scope`, signed by a key for a fleet.
    pub(crate) fn checkpoint(by: (&SigningKey, sig::FleetId), gateway: &str, scope: &str, seq: u64, at_ms: u64, revoked: &[&str]) -> SignedRevocationCheckpoint {
        let c = RevocationCheckpoint {
            authority: PrincipalId::new(gateway).unwrap(),
            scope: scope.into(),
            seq,
            issued_at_ms: at_ms,
            revoked: revoked.iter().map(|t| TermId::new(t).unwrap()).collect(),
        };
        crate::mandate::test_sign::checkpoint(by.0, c, by.1)
    }

    /// `m` signed by a key for a fleet, its possession proof for this call, and its first checkpoint.
    pub(crate) fn present(by: (&SigningKey, sig::FleetId), m: Mandate, operation: &str, resource: &str, arguments: &serde_json::Value) -> PresentedCallMandate {
        let first = checkpoint(by, m.established_by.as_str(), &m.scope, 1, m.valid_from_ms, &[]);
        let proof = crate::mandate::test_sign::possession(by.0, &m, &possession_request(operation, resource, &arguments_digest(arguments)), by.1);
        let grant = crate::mandate::test_sign::grant(by.0, m, by.1);
        PresentedCallMandate::new(grant, &proof, first)
    }

    /// The whole mint for one call.
    #[allow(clippy::too_many_arguments)]
    pub(crate) fn mint(by: (&SigningKey, sig::FleetId), gateway: &str, term: &str, operation: &str, resource: &str, arguments: &serde_json::Value, from_ms: u64, until_ms: u64) -> PresentedCallMandate {
        present(by, mandate(gateway, term, operation, resource, from_ms, until_ms), operation, resource, arguments)
    }
}

/// Identity-and-lifecycle I4 at the authority: `assess_call`, the windows, the sweep and the stop records, with no
/// node. The node-level halves (the KV read, the feeder) are in `call_mandate_tests`.
#[cfg(test)]
mod call_tests {
    use super::call_mint::{checkpoint, mandate, mint, present};
    use super::tests::{external, keys, OP, RES};
    use super::*;
    use crate::mandate::test_sign::FLEET;
    use crate::agent::action_evaluator::MandateState;
    use crate::knowledge::issuer::MemberKeys;
    use crate::mandate::authority::{ClockModel, FreshnessPolicy, ResourceTier};
    use crate::mandate::grant::EntitlementTable;
    use crate::mandate::{PrincipalId, ResourceAuthority};
    use crate::node_id::NodeId;
    use ed25519_dalek::SigningKey;
    use std::collections::HashMap;
    use std::sync::Arc;

    const GW: &str = "node:127.0.0.1:7601";
    const OTHER_GW: &str = "node:127.0.0.1:7602";

    fn gw_key() -> SigningKey {
        SigningKey::from_bytes(&[51u8; 32])
    }
    fn other_key() -> SigningKey {
        SigningKey::from_bytes(&[52u8; 32])
    }
    /// Both gateways are members whose keys this provider holds.
    fn members() -> HashMap<NodeId, MemberKeys> {
        HashMap::from([
            (NodeId::new("127.0.0.1", 7601).unwrap(), MemberKeys { retained: vec![gw_key().verifying_key().to_bytes()], ..Default::default() }),
            (NodeId::new("127.0.0.1", 7602).unwrap(), MemberKeys { retained: vec![other_key().verifying_key().to_bytes()], ..Default::default() }),
        ])
    }
    fn args() -> serde_json::Value {
        serde_json::json!({ "text": "restock aisle 4" })
    }
    /// A provider's authority. `fleet`: grants from every member are entitled — which must not reach `call:`.
    fn provider(fleet: bool) -> Arc<ExecutionAuthority> {
        let (ak, hk) = keys();
        let mut t = EntitlementTable::new();
        t.entitle("depot", PrincipalId::new("operator:acme").unwrap());
        t.entitle_grants(PrincipalId::new("operator:acme").unwrap());
        if fleet {
            t.entitle_grants_from_fleet();
        }
        let gate = ExecutionGate::strict(
            ResourceAuthority::new("depot", 1),
            ResourceTier::Serialised,
            ClockModel { skew_ms: 100 },
            FreshnessPolicy { freshness_ms: 60_000, interval_ms: 20_000, delivery_ms: 5_000 },
        )
        .unwrap();
        Arc::new(ExecutionAuthority::new(gate, GrantVerifier::new(t), external(&ak, &hk)))
    }
    fn state(a: &Assessment) -> Option<MandateState> {
        a.binding.as_ref().map(|b| b.state.clone())
    }
    fn no_local(_: &str) -> Option<Option<bytes::Bytes>> {
        None
    }
    /// A checkpoint as the KV holds it.
    fn stored(c: &SignedRevocationCheckpoint) -> Option<Option<bytes::Bytes>> {
        Some(Some(bytes::Bytes::from(serde_json::to_vec(c).unwrap())))
    }
    fn assess(p: &ExecutionAuthority, gateway: &str, c: &PresentedCallMandate, now: u64) -> Assessment {
        p.assess_call(gateway, OP, RES, &args(), c, now, Some(FLEET), &members(), no_local)
    }
    fn begin(p: &Arc<ExecutionAuthority>, c: &PresentedCallMandate, now: u64) -> WorkGuard {
        let m = &c.grant.mandate;
        p.begin(AuthorizedWork::new(mandate_operation(OP, RES), Some(m.clone()), m.valid_until_ms), Arc::new(move || now))
    }

    /// **Exit 1, at the authority.** A provider that has never seen a call's checkpoint establishes its `call:`
    /// mandate from the carried one, and the work is registered. Seen failing first: with the carried checkpoint not
    /// offered — the stripped form, the only one before the row — the mandate is `Unknown`.
    #[test]
    fn a_call_mandate_is_established_from_its_carried_checkpoint_and_registered() {
        let p = provider(false);
        assert_eq!(p.view_sizes(), (0, 0, 0));
        let c = mint((&gw_key(), FLEET), GW, "c1", OP, RES, &args(), 1_000, 60_000);
        let a = assess(&p, GW, &c, 2_000);
        assert_eq!(state(&a), Some(MandateState::Established), "{a:?}");
        assert_eq!(a.valid_until_ms, Some(60_000));
        assert_eq!(p.view_sizes(), (1, 1, 1), "one checkpoint, one revoked-set entry and one window per admitted call");
        let g = begin(&p, &c, 2_000);
        assert_eq!(p.running_count(), 1);
        drop(g);
        assert_eq!(p.running_count(), 0);
    }

    /// **Exit 2 and N3 (c), D-1.** The same mandate in the first slot — `assess`, where a caller's mandate goes —
    /// establishes nothing, presented by the gateway itself or by a client: a `call:` mandate is never a caller's.
    /// Seen failing first: without the `is_call` arm in `assess_digests`, the reason is the entitlement table's
    /// (`NotEntitled`), which an operator entitling the scope would lift.
    #[test]
    fn a_call_mandate_in_the_first_slot_is_not_a_callers() {
        let (ak, hk) = keys();
        let mut t = EntitlementTable::new();
        // Even entitled by name and from the fleet, the first slot does not take it.
        t.entitle("call:c2", PrincipalId::new(GW).unwrap());
        t.entitle_grants_from_fleet();
        let gate = ExecutionGate::strict(ResourceAuthority::new("depot", 1), ResourceTier::Serialised, ClockModel { skew_ms: 100 }, FreshnessPolicy { freshness_ms: 60_000, interval_ms: 20_000, delivery_ms: 5_000 }).unwrap();
        let p = ExecutionAuthority::new(gate, GrantVerifier::new(t), external(&ak, &hk));
        let c = mint((&gw_key(), FLEET), GW, "c2", OP, RES, &args(), 1_000, 60_000);
        let slot1 = PresentedMandate { grant: c.grant.clone(), possession: c.possession.clone() };
        for caller in [GW, "token:gw/agent-1"] {
            let a = p.assess_arguments(caller, OP, RES, &args(), Some(&slot1), 2_000, Some(FLEET), &members());
            assert!(matches!(state(&a), Some(MandateState::Unknown(ref why)) if why == "a call: mandate is not a caller's"), "{caller}: {a:?}");
        }
        assert_eq!(p.view_sizes(), (0, 0, 0), "and nothing is held for it");
    }

    /// **Exit 3 and N3 (b), (d), D-6.** A `call:` mandate counts only when its issuer and its holder are the gateway
    /// whose envelope carries it. From another gateway's envelope it is `Unknown`; issued by one member for another
    /// is `Unknown`; signed by another member node in the gateway's name is `Unknown` — all with grants entitled from
    /// the whole fleet, which does not reach `call:`. Nothing is held for any of them. Seen failing first: with
    /// `check_call_mandate` verifying under the mandate's own `established_by` — any member an issuer, the spike's
    /// rule — the first is `Established`.
    #[test]
    fn a_call_mandate_counts_only_from_the_gateway_that_issued_and_holds_it() {
        let p = provider(true);
        // (b) The gateway's own mandate, carried in another gateway's envelope.
        let c = mint((&gw_key(), FLEET), GW, "c3", OP, RES, &args(), 1_000, 60_000);
        let a = assess(&p, OTHER_GW, &c, 2_000);
        assert!(matches!(state(&a), Some(MandateState::Unknown(ref why)) if why.contains("the gateway that sent it")), "{a:?}");
        // (d) Issued by the other member, held by the sending gateway: `established_by` is not the holder.
        let mut m = mandate(GW, "c4", OP, RES, 1_000, 60_000);
        m.established_by = PrincipalId::new(OTHER_GW).unwrap();
        let first = checkpoint((&other_key(), FLEET), OTHER_GW, &m.scope, 1, 1_000, &[]);
        let proof = crate::mandate::test_sign::possession(&gw_key(), &m, &possession_request(OP, RES, &arguments_digest(&args())), FLEET);
        let grant = crate::mandate::test_sign::grant(&other_key(), m, FLEET);
        let a = assess(&p, GW, &PresentedCallMandate::new(grant, &proof, first), 2_000);
        assert!(matches!(state(&a), Some(MandateState::Unknown(_))), "{a:?}");
        // Signed by another member's key in the gateway's name: the signature is not the gateway's.
        let forged = mint((&other_key(), FLEET), GW, "c5", OP, RES, &args(), 1_000, 60_000);
        let a = assess(&p, GW, &forged, 2_000);
        assert!(matches!(state(&a), Some(MandateState::Unknown(_))), "{a:?}");
        // A principal that is not a node's.
        let token = mint((&gw_key(), FLEET), "token:gw/agent-1", "c6", OP, RES, &args(), 1_000, 60_000);
        assert!(matches!(state(&assess(&p, "token:gw/agent-1", &token, 2_000)), Some(MandateState::Unknown(_))));
        // A scope that is not `call:{term}`.
        let mut m = mandate(GW, "c7", OP, RES, 1_000, 60_000);
        m.scope = "call:c8".into();
        assert!(matches!(state(&assess(&p, GW, &present((&gw_key(), FLEET), m, OP, RES, &args()), 2_000)), Some(MandateState::Unknown(_))));
        assert_eq!(p.view_sizes(), (0, 0, 0), "a mandate that does not verify plants nothing");
        // And the honest one, last, is established at the same provider.
        assert_eq!(state(&assess(&p, GW, &c, 2_000)), Some(MandateState::Established));
    }

    /// **What else `assess_call` refuses**, each by name: another call's arguments or operation, a window past its
    /// end or longer than the cap, an integer no digest binds, a carried checkpoint for another scope.
    #[test]
    fn a_call_mandate_is_bound_to_its_call_and_its_window() {
        let p = provider(false);
        let c = mint((&gw_key(), FLEET), GW, "c10", OP, RES, &args(), 1_000, 60_000);
        // Other arguments: the possession proof is for this call's digest.
        let a = p.assess_call(GW, OP, RES, &serde_json::json!({ "text": "something else" }), &c, 2_000, Some(FLEET), &members(), no_local);
        assert!(matches!(state(&a), Some(MandateState::Unknown(ref why)) if why.contains("WrongHolder")), "{a:?}");
        // Another resource: the proof and the enumerated operation are for this one.
        let a = p.assess_call(GW, OP, "skill:depot/other@127.0.0.1:9", &args(), &c, 2_000, Some(FLEET), &members(), no_local);
        assert!(matches!(state(&a), Some(MandateState::Unknown(_))), "{a:?}");
        // A mandate enumerating another operation than the one its proof is for.
        let mut m = mandate(GW, "c11", OP, RES, 1_000, 60_000);
        m.operations = vec!["tools/call:tool:other".into()];
        let a = assess(&p, GW, &present((&gw_key(), FLEET), m, OP, RES, &args()), 2_000);
        assert!(matches!(state(&a), Some(MandateState::Refused(MandateRefusal::NotEnumerated { .. }))), "{a:?}");
        // Past its window.
        assert!(matches!(state(&assess(&p, GW, &c, 60_001)), Some(MandateState::Refused(MandateRefusal::OutOfWindow { .. }))));
        // A window longer than the cap: a receiver would hold it that long.
        let long = mint((&gw_key(), FLEET), GW, "c12", OP, RES, &args(), 1_000, 1_000 + crate::mandate::grant::GRANT_TTL_CAP_SECS * 1_000 + 1);
        assert!(matches!(state(&assess(&p, GW, &long, 2_000)), Some(MandateState::Refused(MandateRefusal::OutOfWindow { .. }))));
        let at_cap = mint((&gw_key(), FLEET), GW, "c13", OP, RES, &args(), 1_000, 1_000 + crate::mandate::grant::GRANT_TTL_CAP_SECS * 1_000);
        assert_eq!(state(&assess(&p, GW, &at_cap, 2_000)), Some(MandateState::Established));
        // An integer outside ±(2^53 − 1).
        let big = serde_json::json!({ "id": 9_007_199_254_740_993u64 });
        let c14 = mint((&gw_key(), FLEET), GW, "c14", OP, RES, &big, 1_000, 60_000);
        let a = p.assess_call(GW, OP, RES, &big, &c14, 2_000, Some(FLEET), &members(), no_local);
        assert!(matches!(state(&a), Some(MandateState::Refused(MandateRefusal::UnsafeInteger))), "{a:?}");
        // A checkpoint carried for another scope speaks for nothing, and is not offered.
        let mut c15 = mint((&gw_key(), FLEET), GW, "c15", OP, RES, &args(), 1_000, 60_000);
        c15.checkpoint = checkpoint((&gw_key(), FLEET), GW, "call:c999", 1, 1_000, &[]);
        assert!(matches!(state(&assess(&p, GW, &c15, 2_000)), Some(MandateState::Unknown(ref why)) if why.contains("carried checkpoint")));
        assert_eq!(p.view_sizes().2, 1, "and no window is held for it: only c13's, the one mandate established so far");
        // A carried checkpoint the gateway did not sign: the window is held (the mandate verified), nothing else.
        let before = p.view_sizes();
        let mut c16 = mint((&gw_key(), FLEET), GW, "c16", OP, RES, &args(), 1_000, 60_000);
        c16.checkpoint = checkpoint((&other_key(), FLEET), GW, "call:c16", 1, 1_000, &[]);
        assert!(matches!(state(&assess(&p, GW, &c16, 2_000)), Some(MandateState::Unknown(_))));
        assert_eq!(p.view_sizes(), (before.0, before.1, before.2 + 1));
    }

    /// **Exits 5 and 6, at the authority (bound 1).** A term whose revocation is in the provider's own KV when the
    /// call is admitted is `Refused(Revoked)` there, by name. A call admitted before its revocation arrives is
    /// registered, and stopped by the sweep once the revoking checkpoint is offered; its stop record names the
    /// `call:` scope and term. Re-presented with its stale first checkpoint, it stays refused.
    #[test]
    fn a_revoked_term_is_refused_and_running_work_is_stopped_when_the_revocation_arrives() {
        let p = provider(false);
        // Already revoked in this node's KV: read under the hold, refused before anything is registered.
        let c = mint((&gw_key(), FLEET), GW, "c20", OP, RES, &args(), 1_000, 60_000);
        let revoking = checkpoint((&gw_key(), FLEET), GW, "call:c20", 2, 1_500, &["c20"]);
        let a = p.assess_call(GW, OP, RES, &args(), &c, 2_000, Some(FLEET), &members(), |key| {
            let own = call_revocation_key(GW, "c20", &CallTag::of(&c.grant));
            assert!(key == "call/node:127.0.0.1:7601/c20/checkpoint" || key == own, "{key}");
            if key.ends_with("/checkpoint") { stored(&revoking) } else { None }
        });
        assert!(matches!(state(&a), Some(MandateState::Refused(MandateRefusal::Revoked { ref term })) if term == "c20"), "{a:?}");
        // The race: framed with sequence 1, admitted before the revocation reaches this node.
        let r = mint((&gw_key(), FLEET), GW, "c21", OP, RES, &args(), 1_000, 60_000);
        assert_eq!(state(&assess(&p, GW, &r, 2_000)), Some(MandateState::Established));
        let g = begin(&p, &r, 3_000);
        assert_eq!(p.sweep(2_100), 0, "registered, and nothing has revoked it here yet");
        assert!(p.named_stop_records().is_empty());
        let offered = p.offer_checkpoint(&checkpoint((&gw_key(), FLEET), GW, "call:c21", 2, 1_800, &["c21"]), 2_200, Some(FLEET), &members());
        assert_eq!(offered, CheckpointOffer::Accepted);
        assert_eq!(p.sweep(2_200), 1, "the revoking checkpoint's arrival stops it at the next sweep");
        assert!(g.is_cancelled());
        drop(g);
        let stops = p.named_stop_records();
        assert_eq!(stops.len(), 1);
        assert_eq!((stops[0].scope.as_deref(), stops[0].term.as_deref()), (Some("call:c21"), Some("c21")), "the record names the mandate whose lapse stopped the work");
        assert_eq!(p.stop_records(), vec![stops[0].record], "and `stop_records` is the same records, unchanged in shape");
        // The stale carried checkpoint cannot un-revoke.
        assert!(matches!(state(&assess(&p, GW, &r, 2_300)), Some(MandateState::Refused(MandateRefusal::Revoked { .. }))));
    }

    /// **N4, at the authority: a call registered under both slots.** Two `begin`s, so `running_count` is 2 for one
    /// call; revoking the `call:` term cancels that registration alone and its record names the term; revoking the
    /// grant cancels the other and names the grant. Seen failing first: with the sweep's arm reading `is_grant()`
    /// only, `call:` work is judged by the resource gate and cancelled at the first sweep for its scope, revoked or
    /// not.
    #[test]
    fn a_call_under_both_slots_is_registered_twice_and_each_record_names_its_mandate() {
        let (ak, _) = keys();
        let p = provider(false);
        let c = mint((&gw_key(), FLEET), GW, "c30", OP, RES, &args(), 1_000, 60_000);
        assert_eq!(state(&assess(&p, GW, &c, 2_000)), Some(MandateState::Established));
        // A client's grant, its issuer's first checkpoint held.
        let mut grant = crate::agent::gateway_authority::tests::mandate(1, 60_000);
        grant.scope = "grant:r30".into();
        grant.term = crate::mandate::TermId::new("r30").unwrap();
        let grant_cp = |seq, revoked: &[&str]| {
            let c = crate::mandate::authority::RevocationCheckpoint {
                authority: PrincipalId::new("operator:acme").unwrap(),
                scope: "grant:r30".into(),
                seq,
                issued_at_ms: 1_000,
                revoked: revoked.iter().map(|t| crate::mandate::TermId::new(t).unwrap()).collect(),
            };
            crate::mandate::test_sign::checkpoint(&ak, c, FLEET)
        };
        assert_eq!(p.offer_checkpoint(&grant_cp(1, &[]), 2_000, Some(FLEET), &members()), CheckpointOffer::Accepted);
        let register = |p: &Arc<ExecutionAuthority>| {
            let under_grant = p.begin(AuthorizedWork::new(mandate_operation(OP, RES), Some(grant.clone()), 60_000), Arc::new(|| 2_000));
            (under_grant, begin(p, &c, 2_000))
        };
        let (under_grant, under_call) = register(&p);
        assert_eq!(p.running_count(), 2, "one call, two registrations");
        assert_eq!(p.sweep(2_100), 0, "neither is revoked: `call:` work is not judged by the resource gate");
        // The cancel: the `call:` term revoked.
        let _ = p.offer_checkpoint(&checkpoint((&gw_key(), FLEET), GW, "call:c30", 2, 2_150, &["c30"]), 2_200, Some(FLEET), &members());
        assert_eq!(p.sweep(2_200), 1);
        assert!(under_call.is_cancelled() && !under_grant.is_cancelled());
        // The handler's future drops both guards; only the cancelled one writes a record.
        drop((under_grant, under_call));
        let stops = p.named_stop_records();
        assert_eq!(stops.iter().map(|s| (s.scope.as_deref(), s.term.as_deref())).collect::<Vec<_>>(), vec![(Some("call:c30"), Some("c30"))]);
        assert_eq!(p.running_count(), 0);
        // The other way: a second call under the same grant, the grant revoked.
        let c2 = mint((&gw_key(), FLEET), GW, "c31", OP, RES, &args(), 1_000, 60_000);
        assert_eq!(state(&assess(&p, GW, &c2, 2_300)), Some(MandateState::Established));
        let under_grant = p.begin(AuthorizedWork::new(mandate_operation(OP, RES), Some(grant.clone()), 60_000), Arc::new(|| 2_300));
        let under_call = begin(&p, &c2, 2_300);
        let _ = p.offer_checkpoint(&grant_cp(2, &["r30"]), 2_400, Some(FLEET), &members());
        assert_eq!(p.sweep(2_400), 1);
        assert!(under_grant.is_cancelled() && !under_call.is_cancelled());
        drop((under_grant, under_call));
        assert_eq!(p.named_stop_records().last().map(|s| (s.scope.clone(), s.term.clone())), Some((Some("grant:r30".into()), Some("r30".into()))));
    }

    /// **Exit 9, at the authority: what is held, and until when.** A `call:` checkpoint for a scope this node
    /// admitted no call in is not kept (`NotHeld`). An admitted scope is kept until its mandate's window ends — not
    /// until its work ends — so a cancelled call presented again inside the window stays refused; one sweep past
    /// the window nothing is held, and a late checkpoint for the forgotten scope is not kept either. A second
    /// mandate on the scope with a later window moves the scope's expiry.
    #[test]
    fn a_call_scope_is_held_for_its_window_and_only_where_it_was_admitted() {
        let p = provider(false);
        // Not admitted here: nothing is kept, whatever arrives.
        for seq in 1..=2 {
            assert_eq!(p.offer_checkpoint(&checkpoint((&gw_key(), FLEET), GW, "call:c40", seq, 1_000, &["c40"]), 2_000, Some(FLEET), &members()), CheckpointOffer::NotHeld);
        }
        assert_eq!(p.view_sizes(), (0, 0, 0));
        // Admitted, run, finished, then cancelled late: still held, still refused inside the window.
        let c = mint((&gw_key(), FLEET), GW, "c41", OP, RES, &args(), 1_000, 10_000);
        assert_eq!(state(&assess(&p, GW, &c, 2_000)), Some(MandateState::Established));
        drop(begin(&p, &c, 2_000));
        let _ = p.offer_checkpoint(&checkpoint((&gw_key(), FLEET), GW, "call:c41", 2, 2_500, &["c41"]), 3_000, Some(FLEET), &members());
        p.sweep(9_999);
        assert_eq!(p.view_sizes(), (1, 1, 1), "kept until the window ends, not until the work ends");
        assert!(matches!(state(&assess(&p, GW, &c, 9_999)), Some(MandateState::Refused(MandateRefusal::Revoked { .. }))));
        p.sweep(10_000);
        assert_eq!(p.view_sizes(), (1, 1, 1), "the window's last millisecond is inside it");
        p.sweep(10_001);
        assert_eq!(p.view_sizes(), (0, 0, 0), "one sweep past the window, nothing is held");
        assert_eq!(p.offer_checkpoint(&checkpoint((&gw_key(), FLEET), GW, "call:c41", 3, 9_000, &["c41"]), 10_002, Some(FLEET), &members()), CheckpointOffer::NotHeld);
        assert_eq!(p.view_sizes(), (0, 0, 0), "and a checkpoint arriving late for the forgotten scope is not kept");
        assert!(matches!(state(&assess(&p, GW, &c, 10_002)), Some(MandateState::Refused(MandateRefusal::OutOfWindow { .. }))), "past the window the mandate is refused whatever was forgotten");
        // A second mandate on one scope with a later end moves the scope's expiry.
        let early = mint((&gw_key(), FLEET), GW, "c42", OP, RES, &args(), 1_000, 5_000);
        let late = mint((&gw_key(), FLEET), GW, "c42", OP, RES, &args(), 1_000, 8_000);
        assert_eq!(state(&assess(&p, GW, &early, 2_000)), Some(MandateState::Established));
        assert_eq!(state(&assess(&p, GW, &late, 2_000)), Some(MandateState::Established));
        assert_eq!(state(&assess(&p, GW, &early, 2_000)), Some(MandateState::Established), "and the earlier end, seen again, does not move it back");
        p.sweep(5_001);
        assert_eq!(p.view_sizes().2, 1, "the scope is held while the later mandate can still be presented");
        p.sweep(8_001);
        assert_eq!(p.view_sizes(), (0, 0, 0));
    }

    /// **Exit 10 and #775's H2: one hold reclaims at most its cap, and one sweep reclaims everything expired.**
    /// `RECLAIM_PER_HOLD` × 3 + 10 windows, all expired: a single hold forgets exactly the cap; one sweep, in
    /// repeated holds, forgets them all. Then a sustained rate above one hold's worth per sweep: 2 500 windows
    /// admitted and expired between each of ten sweeps, and after each sweep nothing expired is left. Seen failing
    /// first: with one hold per sweep, the first sweep leaves 2 058 and the backlog grows by 1 476 a round.
    #[test]
    fn a_hold_reclaims_at_most_its_cap_and_a_sweep_reclaims_everything_expired() {
        let p = provider(false);
        let by = PrincipalId::new(GW).unwrap();
        let fill = |from: usize, n: usize, until: u64| {
            let mut st = p.state.lock().unwrap();
            for i in from..from + n {
                assert!(st.keep_call_window(&by, &format!("call:w{i}"), until + (i as u64 % 7)));
            }
        };
        fill(0, RECLAIM_PER_HOLD * 3 + 10, 1_000);
        assert_eq!(p.state.lock().unwrap().reclaim_call_windows(2_000.into()), RECLAIM_PER_HOLD, "one hold, one cap");
        assert_eq!(p.view_sizes().2, RECLAIM_PER_HOLD * 2 + 10);
        p.sweep(2_000);
        assert_eq!(p.view_sizes().2, 0, "one sweep, everything expired");
        assert!(p.state.lock().unwrap().call_windows_by_gateway.is_empty(), "and the per-gateway count with it");
        for round in 0..10usize {
            let now = 10_000 * (round as u64 + 1);
            fill(round * 2_500, 2_500, now);
            p.sweep(now + 100);
            assert_eq!(p.view_sizes().2, 0, "round {round}: a sweep keeps up with 2 500 expired windows");
        }
    }

    /// **A node that was silent for a day takes work at its full rate at once, and so does one whose clock leaps**: the windows of calls that end in the
    /// two hours in which the leap is not believed make room as they end. What was there before the leap is still held: the clock may be wrong. Seen
    /// failing with the windows reclaimed by the time that is believed alone: refused after 65,536 calls from one gateway.
    #[test]
    fn the_windows_make_room_while_a_leap_is_not_believed() {
        const MIN: u64 = 60_000;
        for (clock, from) in mycelium_core::decision_clock::after_a_silent_day_and_after_a_leap() {
            let p = provider(false);
            let gw = PrincipalId::new(GW).unwrap();
            let hold = |name: String, until: u64| p.state.lock().unwrap().keep_call_window(&gw, &name, until);
            assert!(hold("call:before".into(), from - 24 * 60 * MIN + 5 * MIN));
            // Three times the cap in two hours, each window five minutes long.
            let (steps, each) = (23, MAX_CALL_WINDOWS_PER_GATEWAY / 7);
            for step in 0..steps {
                let now = clock.at(from + step * 5 * MIN);
                p.sweep(now);
                let taken = (0..each).take_while(|i| hold(format!("call:{step}-{i}"), now.ended_ms + 5 * MIN)).count();
                assert_eq!(taken, each, "refused after {} calls", step as usize * each + taken);
            }
            let held = |name: &str| p.state.lock().unwrap().call_windows.contains_key(&(gw.clone(), name.to_string()));
            assert!(held("call:before") && !held("call:0-0"));
            p.sweep(clock.at(from + 121 * MIN));
            assert!(!held("call:before"), "the leap is believed by now");
        }
    }

    /// **#775's H2: the windows a node holds are capped, per gateway and in all, and the term is one short key
    /// segment.** At a cap a new `call:` mandate is not established and the refusal is counted; a scope already held
    /// is still assessed; another gateway is unaffected by the first's cap; and room returns when windows expire. A
    /// term holding a `/`, or longer than 64 bytes, is not established and holds nothing. Seen failing first: with
    /// the caps and the term check taken out, each is `Established`.
    #[test]
    fn the_windows_held_are_capped_and_a_term_is_one_short_segment() {
        let p = provider(false);
        let (gw, other) = (PrincipalId::new(GW).unwrap(), PrincipalId::new(OTHER_GW).unwrap());
        let held = mint((&gw_key(), FLEET), GW, "held", OP, RES, &args(), 1_000, 60_000);
        assert_eq!(state(&assess(&p, GW, &held, 2_000)), Some(MandateState::Established));
        {
            let mut st = p.state.lock().unwrap();
            for i in 1..MAX_CALL_WINDOWS_PER_GATEWAY {
                assert!(st.keep_call_window(&gw, &format!("call:w{i}"), 5_000));
            }
        }
        assert_eq!(p.view_sizes().2, MAX_CALL_WINDOWS_PER_GATEWAY);
        let over = mint((&gw_key(), FLEET), GW, "over", OP, RES, &args(), 1_000, 60_000);
        let a = assess(&p, GW, &over, 2_000);
        assert!(matches!(state(&a), Some(MandateState::Unknown(ref why)) if why.contains("as many call: windows")), "{a:?}");
        assert_eq!((p.call_windows_refused(), p.view_sizes().2), (1, MAX_CALL_WINDOWS_PER_GATEWAY), "refused, counted, nothing held");
        assert_eq!(state(&assess(&p, GW, &held, 2_000)), Some(MandateState::Established), "a scope already held is still assessed");
        let theirs = mint((&other_key(), FLEET), OTHER_GW, "theirs", OP, RES, &args(), 1_000, 60_000);
        assert_eq!(state(&assess(&p, OTHER_GW, &theirs, 2_000)), Some(MandateState::Established), "another gateway has its own room");
        // The cap in all: three more gateways' worth fills it.
        {
            let mut st = p.state.lock().unwrap();
            let mut n = st.call_windows.len();
            for g in 0..8 {
                let by = PrincipalId::new(format!("node:10.0.0.{g}:1")).unwrap();
                for i in 0..MAX_CALL_WINDOWS_PER_GATEWAY {
                    if n == MAX_CALL_WINDOWS {
                        break;
                    }
                    assert!(st.keep_call_window(&by, &format!("call:w{i}"), 5_000));
                    n += 1;
                }
            }
            assert_eq!(st.call_windows.len(), MAX_CALL_WINDOWS);
            assert!(!st.keep_call_window(&other, "call:one-more", 5_000), "the cap in all, for a gateway under its own");
        }
        let more = mint((&other_key(), FLEET), OTHER_GW, "more", OP, RES, &args(), 1_000, 60_000);
        assert!(matches!(state(&assess(&p, OTHER_GW, &more, 2_000)), Some(MandateState::Unknown(_))));
        assert_eq!(p.call_windows_refused(), 2);
        // Room returns when windows expire.
        p.sweep(5_100);
        assert_eq!(p.view_sizes().2, 2, "only the two 60 s windows are left");
        assert_eq!(state(&assess(&p, GW, &over, 5_200)), Some(MandateState::Established));

        // The term's shape.
        let q = provider(false);
        let long = "t".repeat(crate::mandate::grant::CALL_TERM_MAX_BYTES + 1);
        for term in ["a/b", "x/checkpoint", "../../sys/x", long.as_str()] {
            let c = mint((&gw_key(), FLEET), GW, term, OP, RES, &args(), 1_000, 60_000);
            assert!(matches!(state(&assess(&q, GW, &c, 2_000)), Some(MandateState::Unknown(_))), "term {term:?}");
        }
        assert_eq!(q.view_sizes(), (0, 0, 0));
        let at_cap = mint((&gw_key(), FLEET), GW, &"t".repeat(crate::mandate::grant::CALL_TERM_MAX_BYTES), OP, RES, &args(), 1_000, 60_000);
        assert_eq!(state(&assess(&q, GW, &at_cap, 2_000)), Some(MandateState::Established));
    }

    /// **#775's confirm round: a gateway is the canonical name of its node.** One IPv6 node has many spellings, all
    /// verifying under its one key. Only `node:{NodeId}` is established; the aliases are not, hold nothing, and so
    /// cannot count as further gateways against the per-gateway cap or name other KV keys. Seen failing first: with
    /// the canonical check taken out, each alias is `Established` and the node holds four windows for one gateway.
    #[test]
    fn a_gateway_is_the_canonical_name_of_its_node() {
        let p = provider(false);
        let node = NodeId::new("::1", 7603).unwrap();
        let key = SigningKey::from_bytes(&[53u8; 32]);
        let members = HashMap::from([(node.clone(), MemberKeys { retained: vec![key.verifying_key().to_bytes()], ..Default::default() })]);
        let canonical = format!("node:{node}");
        for (i, alias) in ["node:[0:0:0:0:0:0:0:1]:7603", "node:[0::1]:7603", "node:[::0:1]:7603", "node:[::1]:07603"].into_iter().enumerate() {
            if alias == canonical {
                continue;
            }
            // The alias parses to the same node, so the signatures verify: only the spelling differs.
            assert_eq!(crate::knowledge::IssuerId::new(alias).and_then(|a| a.member_node()), Some(node.clone()), "{alias}");
            let c = mint((&key, FLEET), alias, &format!("a{i}"), OP, RES, &args(), 1_000, 60_000);
            let a = p.assess_call(alias, OP, RES, &args(), &c, 2_000, Some(FLEET), &members, no_local);
            assert!(matches!(state(&a), Some(MandateState::Unknown(_))), "{alias}: {a:?}");
        }
        assert_eq!(p.view_sizes(), (0, 0, 0), "an alias holds nothing");
        let c = mint((&key, FLEET), &canonical, "a9", OP, RES, &args(), 1_000, 60_000);
        assert_eq!(state(&p.assess_call(&canonical, OP, RES, &args(), &c, 2_000, Some(FLEET), &members, no_local)), Some(MandateState::Established), "{canonical}");
        assert_eq!(p.view_sizes().2, 1);
    }

    /// **#775's L2, L5 and L7.** A `call:` mandate that enumerates its call's operation *and another* is refused: it
    /// enumerates one. `call:` work registered past its mandate's window is stopped at that window by the sweep,
    /// whatever `not_after_ms` it was registered with. And no entitlement table entitles a `call:` scope, named or
    /// not, so `GrantVerifier::check` — what capability backing and an agent's own wait call — never finds one
    /// `Valid`. Seen failing first: each with its arm taken out.
    #[test]
    fn a_call_mandate_enumerates_one_operation_ends_at_its_window_and_is_entitled_by_no_table() {
        let p = provider(false);
        let mut m = mandate(GW, "c80", OP, RES, 1_000, 60_000);
        m.operations.push("tools/call:tool:other".into());
        let a = assess(&p, GW, &present((&gw_key(), FLEET), m, OP, RES, &args()), 2_000);
        assert!(matches!(state(&a), Some(MandateState::Refused(MandateRefusal::NotEnumerated { .. }))), "{a:?}");

        let c = mint((&gw_key(), FLEET), GW, "c81", OP, RES, &args(), 1_000, 10_000);
        assert_eq!(state(&assess(&p, GW, &c, 2_000)), Some(MandateState::Established));
        // Registered with a literal, past the mandate's window (`AuthorizedWork::new` would clamp it).
        let work = AuthorizedWork { operation: mandate_operation(OP, RES), mandate: Some(c.grant.mandate.clone()), not_after_ms: u64::MAX };
        let g = p.begin(work, Arc::new(|| 2_000));
        assert_eq!(p.sweep(10_000), 0, "inside the window");
        assert_eq!(p.sweep(10_001), 1, "stopped at the mandate's window, not at the registration's");
        drop(g);

        let mut t = EntitlementTable::new();
        t.entitle("call:c82", PrincipalId::new(GW).unwrap());
        t.entitle(crate::mandate::grant::CALL_SCOPE_PREFIX, PrincipalId::new(GW).unwrap());
        t.entitle_grants_from_fleet();
        assert!(!t.is_entitled("call:c82", &PrincipalId::new(GW).unwrap()));
        let c82 = mint((&gw_key(), FLEET), GW, "c82", OP, RES, &args(), 1_000, 60_000);
        let proof = sig::Signature::from_base64(&c82.possession).unwrap();
        let (ak, hk) = keys();
        let verdict = GrantVerifier::new(t).check(&c82.grant, &possession_request(OP, RES, &arguments_digest(&args())), Some(&proof), 2_000, FLEET, &members(), &external(&ak, &hk));
        assert_eq!(verdict, GrantVerdict::NotEntitled);
    }

    /// **Exit 11 and N5 (b): the start rule.** A reader that started after a call was minted — a restarted
    /// provider, where no window table is persisted (D-4) — still establishes it: a `call:` checkpoint is exempt from
    /// the start rule as a grant's is. And N5 (a) at the view: the same reader, finding the revoking checkpoint in
    /// its KV, refuses the call. Seen failing first: under the `grant:`-only exemption the first is `Unknown`.
    #[test]
    fn a_call_minted_before_a_restart_is_established_after_it_and_a_revoked_one_refused() {
        let p = provider(false);
        p.mark_started(50_000);
        let c = mint((&gw_key(), FLEET), GW, "c50", OP, RES, &args(), 1_000, 90_000);
        let a = assess(&p, GW, &c, 51_000);
        assert_eq!(state(&a), Some(MandateState::Established), "{a:?}");
        // A fresh reader again; this time its KV holds the revocation written before it restarted.
        let q = provider(false);
        q.mark_started(50_000);
        let revoking = checkpoint((&gw_key(), FLEET), GW, "call:c50", 2, 2_000, &["c50"]);
        let a = q.assess_call(GW, OP, RES, &args(), &c, 51_000, Some(FLEET), &members(), |key| if key.ends_with("/checkpoint") { stored(&revoking) } else { None });
        assert!(matches!(state(&a), Some(MandateState::Refused(MandateRefusal::Revoked { .. }))), "{a:?}");
        // A standing scope is still under the rule.
        let (ak, _) = keys();
        let old = crate::agent::gateway_authority::tests::checkpoint(&ak, 1, 1_000, &[]);
        assert!(matches!(p.offer_checkpoint(&old, 51_000, Some(FLEET), &members()), CheckpointOffer::IssuedBeforeStart { .. }));
    }

    /// **The wire shape of `cm`.** A `PresentedCallMandate` round-trips, its checkpoint's signature is base64 on
    /// the wire, and a mandate without a checkpoint does not parse — the checkpoint is required.
    #[test]
    fn a_presented_call_mandate_carries_its_checkpoint_with_a_base64_signature() {
        let c = mint((&gw_key(), FLEET), GW, "c60", OP, RES, &args(), 1_000, 60_000);
        let v = serde_json::to_value(&c).unwrap();
        let carried = v["checkpoint"]["signature"].as_str().expect("base64, not an array");
        assert_eq!(sig::Signature::from_base64(carried).unwrap(), c.checkpoint.signature);
        assert!(v["grant"]["signature"].is_string(), "the mandate's too");
        assert_eq!(v["checkpoint"]["checkpoint"]["scope"], "call:c60");
        assert_eq!(serde_json::from_value::<PresentedCallMandate>(v.clone()).unwrap(), c);
        let mut bare = v.clone();
        bare.as_object_mut().unwrap().remove("checkpoint");
        assert!(serde_json::from_value::<PresentedCallMandate>(bare).is_err());
        let mut array = v;
        array["checkpoint"]["signature"] = serde_json::json!(c.checkpoint.signature.to_bytes());
        assert!(serde_json::from_value::<PresentedCallMandate>(array).is_err(), "the array form is not accepted");
        println!("cm: {} B as JSON (its checkpoint {} B)", serde_json::to_vec(&c).unwrap().len(), serde_json::to_vec(&serde_json::to_value(&c).unwrap()["checkpoint"]).unwrap().len());
    }

    /// **Exit 10's measurement: how long row 43 is held for `call:` mandates**, at the caps — `MAX_CALL_WINDOWS`
    /// windows over four gateways, 64-byte terms, all expiring together. Timed: one reclaiming hold, a sweep with
    /// nothing expired, the feeder fallback's snapshot of 256, and `assess_call` (2 000 calls, its KV copy new each
    /// time, so four signature checks). Run in release, `--ignored --nocapture`; the figures are on the lock-order row.
    #[test]
    #[ignore = "a measurement: cargo test --release --lib --features compliance,a2a row_43s_hold_is_measured -- --ignored --nocapture"]
    fn row_43s_hold_is_measured_at_the_caps() {
        use std::time::{Duration, Instant};
        let p = provider(false);
        let pad = "t".repeat(crate::mandate::grant::CALL_TERM_MAX_BYTES - 8);
        {
            let mut st = p.state.lock().unwrap();
            for g in 0..4 {
                let by = PrincipalId::new(format!("node:10.0.0.{g}:1")).unwrap();
                for i in 0..MAX_CALL_WINDOWS_PER_GATEWAY {
                    assert!(st.keep_call_window(&by, &format!("call:{pad}{i:08}"), 10_000));
                }
            }
        }
        assert_eq!(p.view_sizes().2, MAX_CALL_WINDOWS);
        let t = Instant::now();
        p.sweep(9_000);
        let idle = t.elapsed();
        let t = Instant::now();
        let chunk = p.held_call_scopes_after(None, 256);
        let snapshot = t.elapsed();
        assert_eq!(chunk.len(), 256);
        let (mut holds, mut worst) = (0usize, Duration::ZERO);
        let total = Instant::now();
        loop {
            let t = Instant::now();
            let n = p.state.lock().unwrap().reclaim_call_windows(10_001.into());
            worst = worst.max(t.elapsed());
            holds += 1;
            if n < RECLAIM_PER_HOLD {
                break;
            }
        }
        let drained = total.elapsed();
        assert_eq!(p.view_sizes().2, 0);
        let calls: Vec<_> = (0..2_000).map(|i| mint((&gw_key(), FLEET), GW, &format!("{pad}{i:08}"), OP, RES, &args(), 1_000, 60_000)).collect();
        let mut us: Vec<f64> = calls
            .iter()
            .map(|c| {
                let kv = stored(&checkpoint((&gw_key(), FLEET), GW, &c.grant.mandate.scope, 2, 1_500, &[]));
                let t = Instant::now();
                let a = p.assess_call(GW, OP, RES, &args(), c, 2_000, Some(FLEET), &members(), |key| if key.ends_with("/checkpoint") { kv.clone() } else { None });
                let took = t.elapsed().as_secs_f64() * 1e6;
                assert_eq!(state(&a), Some(MandateState::Established));
                took
            })
            .collect();
        us.sort_by(|a, b| a.partial_cmp(b).unwrap());
        println!(
            "row 43, {MAX_CALL_WINDOWS} call: windows, 64-byte terms: sweep with nothing expired {idle:?}; feeder fallback snapshot of 256 {snapshot:?}; {holds} reclaiming holds, worst {worst:?}, all drained in {drained:?}; assess_call (whole call, 4 signature checks) mean {:.0} µs, p99 {:.0} µs, worst {:.0} µs",
            us.iter().sum::<f64>() / us.len() as f64,
            us[us.len() * 99 / 100],
            us[us.len() - 1]
        );
    }
}

/// Identity-and-lifecycle I4, PR 3a, at the authority: what #799's review found in the cancel-forward's hold and its
/// stop records.
#[cfg(test)]
mod call_cancel_tests {
    use super::call_mint::{checkpoint, mint};
    use super::tests::{external, keys, OP, RES};
    use super::*;
    use crate::mandate::test_sign::FLEET;
    use crate::agent::action_evaluator::MandateState;
    use crate::knowledge::issuer::MemberKeys;
    use crate::mandate::authority::{ClockModel, FreshnessPolicy, ResourceTier};
    use crate::mandate::grant::EntitlementTable;
    use crate::mandate::{PrincipalId, ResourceAuthority};
    use crate::node_id::NodeId;
    use ed25519_dalek::SigningKey;
    use std::collections::HashMap;
    use std::sync::Arc;

    const A: &str = "node:127.0.0.1:7701";
    const B: &str = "node:127.0.0.1:7702";

    fn key_a() -> SigningKey {
        SigningKey::from_bytes(&[61u8; 32])
    }
    fn key_b() -> SigningKey {
        SigningKey::from_bytes(&[62u8; 32])
    }
    fn members() -> HashMap<NodeId, MemberKeys> {
        HashMap::from([
            (NodeId::new("127.0.0.1", 7701).unwrap(), MemberKeys { retained: vec![key_a().verifying_key().to_bytes()], ..Default::default() }),
            (NodeId::new("127.0.0.1", 7702).unwrap(), MemberKeys { retained: vec![key_b().verifying_key().to_bytes()], ..Default::default() }),
        ])
    }
    fn args() -> serde_json::Value {
        serde_json::json!({ "text": "restock aisle 4" })
    }
    fn provider() -> Arc<ExecutionAuthority> {
        let (ak, hk) = keys();
        let gate = ExecutionGate::strict(
            ResourceAuthority::new("depot", 1),
            ResourceTier::Serialised,
            ClockModel { skew_ms: 100 },
            FreshnessPolicy { freshness_ms: 60_000, interval_ms: 20_000, delivery_ms: 5_000 },
        )
        .unwrap();
        Arc::new(ExecutionAuthority::new(gate, GrantVerifier::new(EntitlementTable::new()), external(&ak, &hk)))
    }
    fn p(s: &str) -> PrincipalId {
        PrincipalId::new(s).unwrap()
    }

    /// **#956: a stop that may have aged out of the records is not "finished on its own".** Call `c50` is stopped here
    /// and its record evicted; `c51`, registered after that eviction, completes on its own — no record pushed since its
    /// registration has aged out, so the provider may still say it finished on its own. `c52` is registered, stopped, and
    /// its record evicted: it may have been forgotten, and so may `c51` now (a record pushed after its registration has
    /// gone — the provider cannot tell whose). A scope with no window held reads as forgotten. Seen failing first with
    /// `call_stop_may_be_forgotten` planted to answer `false`.
    #[test]
    fn a_stop_evicted_since_a_calls_registration_may_be_forgotten() {
        let a = provider();
        let run = |term: &str, stop: bool| {
            let c = mint((&key_a(), FLEET), A, term, OP, RES, &args(), 1_000, 60_000);
            let s = a.assess_call(A, OP, RES, &args(), &c, 2_000, Some(FLEET), &members(), |_| None);
            assert_eq!(s.binding.map(|b| b.state), Some(MandateState::Established));
            let m = &c.grant.mandate;
            let guard = a.begin(AuthorizedWork::new(mandate_operation(OP, RES), Some(m.clone()), m.valid_until_ms), Arc::new(|| 3_000));
            if stop {
                let scope = format!("call:{term}");
                let revoking = checkpoint((&key_a(), FLEET), A, &scope, 2, 2_500, &[term]);
                assert_eq!(a.hold_call_revocation(&p(A), &revoking, 2_600, Some(FLEET), &members()), CallRevocationHeld::Held { registered: true });
                assert_eq!(a.sweep(2_700), 1);
            }
            drop(guard);
        };
        run("c50", true);
        assert_eq!(a.call_stop_recorded(&p(A), "call:c50", "c50"), Some(true));
        assert!(!a.call_stop_may_be_forgotten(&p(A), "call:c50"), "its record is kept, nothing evicted");
        a.evict_stop_records();
        assert_eq!(a.call_stop_recorded(&p(A), "call:c50", "c50"), None);
        assert!(a.call_stop_may_be_forgotten(&p(A), "call:c50"), "its stop aged out");
        run("c51", false);
        assert!(!a.call_stop_may_be_forgotten(&p(A), "call:c51"), "evicted before it was registered: it finished on its own");
        run("c52", true);
        a.evict_stop_records();
        assert!(a.call_stop_may_be_forgotten(&p(A), "call:c52"), "its stop aged out");
        assert!(a.call_stop_may_be_forgotten(&p(A), "call:c51"), "a record pushed since its registration aged out: whose is not known");
        assert!(a.call_stop_may_be_forgotten(&p(A), "call:c99"), "no window held: nothing to read the mark from");
    }

    /// **L1: a stop record answers only for its own gateway's term.** Terms are `c{n}` of each gateway's own clock, so
    /// gateway A's `c42` and gateway B's `c42` are two calls. A's call is admitted, registered and stopped here; B's
    /// cancel of its own `c42` is not answered from A's record. Seen failing first with `call_stop_recorded` matching
    /// on the scope and term alone: B was answered `Some(true)`.
    #[test]
    fn a_stop_record_answers_only_for_its_own_gateways_term() {
        let a = provider();
        let c = mint((&key_a(), FLEET), A, "c42", OP, RES, &args(), 1_000, 60_000);
        let s = a.assess_call(A, OP, RES, &args(), &c, 2_000, Some(FLEET), &members(), |_| None);
        assert_eq!(s.binding.map(|b| b.state), Some(MandateState::Established));
        let m = &c.grant.mandate;
        let guard = a.begin(AuthorizedWork::new(mandate_operation(OP, RES), Some(m.clone()), m.valid_until_ms), Arc::new(|| 3_000));
        let revoking = checkpoint((&key_a(), FLEET), A, "call:c42", 2, 2_500, &["c42"]);
        assert_eq!(a.hold_call_revocation(&p(A), &revoking, 2_600, Some(FLEET), &members()), CallRevocationHeld::Held { registered: true });
        assert_eq!(a.sweep(2_700), 1);
        drop(guard);
        assert_eq!(a.call_stop_recorded(&p(A), "call:c42", "c42"), Some(true), "A's own record");
        assert_eq!(a.call_stop_recorded(&p(B), "call:c42", "c42"), None, "never B's");
    }

    /// **A reader never finds a stopped call with neither its registration nor its stop record** (#816's review, a race
    /// since PR 3a). The provider's answer to a cancel-forward reads the registrations under the term and then the
    /// stop record (`call_cancel::answer`); a cancelled guard's drop does two things under two locks. Between them —
    /// where the hook reads as the answer does — the call is still registered **and** its record is kept, so the
    /// answer waits for the end or reads `stopped`, never `not_running`. Seen failing first with the drop's old order
    /// planted back (the registration removed before the record was pushed): at the hook the registration was
    /// already gone, `(0, 0)` — in that order a reader landing before the push found no registration and no record.
    #[test]
    fn a_stopped_calls_registration_is_removed_only_after_its_stop_record_is_kept() {
        let a = provider();
        let c = mint((&key_a(), FLEET), A, "c43", OP, RES, &args(), 1_000, 60_000);
        let s = a.assess_call(A, OP, RES, &args(), &c, 2_000, Some(FLEET), &members(), |_| None);
        assert_eq!(s.binding.map(|b| b.state), Some(MandateState::Established));
        let m = &c.grant.mandate;
        let guard = a.begin(AuthorizedWork::new(mandate_operation(OP, RES), Some(m.clone()), m.valid_until_ms), Arc::new(|| 3_000));
        let revoking = checkpoint((&key_a(), FLEET), A, "call:c43", 2, 2_500, &["c43"]);
        assert_eq!(a.hold_call_revocation(&p(A), &revoking, 2_600, Some(FLEET), &members()), CallRevocationHeld::Held { registered: true });
        assert_eq!(a.sweep(2_700), 1);
        let seen = Arc::new(std::sync::Mutex::new(Vec::new()));
        let (a2, seen2) = (Arc::clone(&a), Arc::clone(&seen));
        call_hooks::HOOKS.pin().insert(
            call_hooks::key(&a),
            Arc::new(move |stage| {
                if stage == call_hooks::Stage::StopRecordedBeforeRemoval {
                    seen2.lock().unwrap().push((a2.call_registrations(&p(A), "call:c43"), a2.call_stop_recorded(&p(A), "call:c43", "c43")));
                }
            }),
        );
        drop(guard);
        call_hooks::HOOKS.pin().remove(&call_hooks::key(&a));
        assert_eq!(*seen.lock().unwrap(), vec![((1, 0), Some(true))], "between the drop's two steps: still registered, and the stop already on record");
        assert_eq!((a.call_registrations(&p(A), "call:c43"), a.call_stop_recorded(&p(A), "call:c43", "c43")), ((0, 0), Some(true)), "after it: ended, and stopped");
    }

    /// **A sweep never cancels work that has already ended, and a cancelled guard always leaves a stop record**
    /// (#816's confirm round, R1). Work ending on its own is dropped while its term's revocation is held; a sweep lands
    /// at the start of the drop (the hook), before the guard reads its flag — the sweep `call_cancel::answer` runs. The
    /// sweep finds the registration and cancels it, so the stop was asked before the work ended: the guard must keep a
    /// record, and a reader must find it. Seen failing first with the drop's previous shape planted back (the flag read
    /// before the hook, the registration removed after it): the sweep cancelled the registration, which was then
    /// removed with no record — and a forward's answer would have said `stopped` for a call it never saw stop. The
    /// other order — the guard first — is the plain drop: no record, nothing to sweep.
    #[test]
    fn a_sweep_never_cancels_ended_work_and_a_cancelled_guard_always_leaves_a_record() {
        let a = provider();
        let c = mint((&key_a(), FLEET), A, "c44", OP, RES, &args(), 1_000, 60_000);
        let s = a.assess_call(A, OP, RES, &args(), &c, 2_000, Some(FLEET), &members(), |_| None);
        assert_eq!(s.binding.map(|b| b.state), Some(MandateState::Established));
        let m = &c.grant.mandate;
        let guard = a.begin(AuthorizedWork::new(mandate_operation(OP, RES), Some(m.clone()), m.valid_until_ms), Arc::new(|| 3_000));
        let revoking = checkpoint((&key_a(), FLEET), A, "call:c44", 2, 2_500, &["c44"]);
        assert_eq!(a.hold_call_revocation(&p(A), &revoking, 2_600, Some(FLEET), &members()), CallRevocationHeld::Held { registered: true });
        let swept = Arc::new(std::sync::atomic::AtomicUsize::new(0));
        let (a2, swept2) = (Arc::clone(&a), Arc::clone(&swept));
        call_hooks::HOOKS.pin().insert(
            call_hooks::key(&a),
            Arc::new(move |stage| {
                if stage == call_hooks::Stage::BeforeEndingCheck {
                    swept2.fetch_add(a2.sweep(2_700), std::sync::atomic::Ordering::SeqCst);
                }
            }),
        );
        drop(guard);
        call_hooks::HOOKS.pin().remove(&call_hooks::key(&a));
        assert_eq!(swept.load(std::sync::atomic::Ordering::SeqCst), 1, "the sweep found the work still registered and asked it to stop");
        assert_eq!(a.call_registrations(&p(A), "call:c44"), (0, 0));
        assert_eq!(a.call_stop_recorded(&p(A), "call:c44", "c44"), Some(true), "a stop asked before the work ended has its record");
        // Once ended, nothing is left for a sweep to cancel.
        assert_eq!(a.sweep(2_800), 0);
    }

    /// **M3: holds from cancel-forwards have a budget of their own, per sender, and take nothing admitted calls need.**
    /// A sender's revocations for calls this node never admitted are held up to `MAX_CALL_HOLDS_PER_GATEWAY`; past it
    /// each is `NotHeld` and counted (`call_holds_refused`); the windows of admitted calls are untouched, and a call
    /// from the same gateway is still admitted. Seen failing first with the holds taken as admitted windows
    /// (`keep_call_window`) under no budget of their own: the sender's 1 025th hold was held.
    #[test]
    fn holds_from_cancel_forwards_have_a_per_sender_budget_apart_from_admitted_calls() {
        let a = provider();
        for i in 0..MAX_CALL_HOLDS_PER_GATEWAY {
            let cp = checkpoint((&key_b(), FLEET), B, &format!("call:h{i}"), 2, 10, &[&format!("h{i}")]);
            assert_eq!(a.hold_call_revocation(&p(B), &cp, 10, Some(FLEET), &members()), CallRevocationHeld::Held { registered: false }, "hold {i}");
        }
        let over = checkpoint((&key_b(), FLEET), B, "call:hx", 2, 10, &["hx"]);
        assert_eq!(a.hold_call_revocation(&p(B), &over, 10, Some(FLEET), &members()), CallRevocationHeld::NotHeld, "past the sender's budget");
        assert_eq!((a.call_holds_refused(), a.call_windows_refused()), (1, 0), "counted as a hold refused, not an admitted window");
        let c = mint((&key_b(), FLEET), B, "c7", OP, RES, &args(), 1_000, 60_000);
        let s = a.assess_call(B, OP, RES, &args(), &c, 2_000, Some(FLEET), &members(), |_| None);
        assert_eq!(s.binding.map(|b| b.state), Some(MandateState::Established), "an admitted call from the same gateway still gets its window");
        // Another sender's holds are its own budget.
        let cp = checkpoint((&key_a(), FLEET), A, "call:h0", 2, 10, &["h0"]);
        assert_eq!(a.hold_call_revocation(&p(A), &cp, 10, Some(FLEET), &members()), CallRevocationHeld::Held { registered: false });
    }
}
