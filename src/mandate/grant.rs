//! **Signed, portable mandate grants** (Boundary H item P2) —
//! [`docs/design/knowledge-issuer-binding.md`](../../../docs/design/knowledge-issuer-binding.md) §5.
//!
//! # The gap this closes
//!
//! A [`Mandate`] was an unsigned struct. Its epoch was verified only inside the protected resource
//! (the wiki's fence and pre-receive hook), so a *reader* elsewhere — deciding whether a capability's
//! advertiser is authorised, say — had nothing it could check. P2 makes an appointment portable: the
//! establishing authority signs it, and any reader can verify it without reaching the resource.
//!
//! # A signature proves who issued it. Four checks decide whether it counts.
//!
//! 1. **Issuance.** The grant verifies, through issuer binding's two admissible paths, under a key
//!    the reader holds for `established_by`. A grant signed under a revoked key is refused.
//! 2. **Entitlement.** The signer is entitled for that scope, by the reader's **configured**
//!    [`EntitlementTable`]. A signature never establishes entitlement on its own. Until the
//!    consensus acceptance gate passes, configuration is the only source of entitlement: no claim
//!    here rests on exclusive authority established by election.
//! 3. **Currency.** It is within its validity window, and not superseded: the reader retains the
//!    highest epoch it has verified per scope. A lower epoch is [`GrantVerdict::Superseded`]. Two
//!    *different* grants at the same scope and epoch are [`GrantVerdict::ConflictingAppointments`]:
//!    neither backs anything exclusive, and both are reported.
//! 4. **Possession.** The presenter proves it is the holder: the holder's signature over the digest
//!    of this grant and the specific request it is presented with ([`prove_possession`]). A grant
//!    presented by anyone else is [`GrantVerdict::WrongHolder`].
//!
//! # What this does not do
//!
//! It does not enforce anything at a resource: the in-store fence remains the enforcing check for
//! mandated writes. A verified grant is **evidence of an appointment**, not a bearer token, and it
//! carries no transferable credential (threat model §6). The retained epochs are in memory; a
//! reader that restarts must see grants again before it knows what supersedes what.

use crate::mandate::Moment;
use std::collections::{BTreeMap, BTreeSet};

use mycelium_core::sig;
use serde::{Deserialize, Serialize};

use super::{Mandate, PrincipalId};
use crate::knowledge::issuer::{
    verify_record_by, Authenticity, MemberKeySource, TrustedExternalIssuers, UnverifiableReason,
};
use crate::knowledge::IssuerId;

/// A **grant** (adopter-surface X3) is a mandate a supervisor issues for one call: its scope is
/// `grant:{request}` — one scope per grant, so the one-appointment-per-scope rule of
/// [`GrantVerifier::check`] never makes two grants conflict — its holder is the agent, its `established_by` the
/// issuing node, and its binding rides **inside the signed operations** as `bound:args:{sha256 hex}` and
/// `bound:policy:{revision}` beside the one operation it permits. A reader that does not know the convention sees
/// two operations no call can name; a reader that does ([`Mandate::grant_binding`]) refuses a call whose arguments
/// or policy revision differ ([`crate::mandate::MandateRefusal::BoundToOtherArguments`], `BoundToOtherPolicy`).
/// The `Mandate` type and its canonical bytes are unchanged, so every existing mandate and signature stands.
pub const GRANT_SCOPE_PREFIX: &str = "grant:";

/// The longest window a grant is issued for, in seconds (identity-and-lifecycle I4): the cap
/// `POST /gateway/grants/{agent}/{request}` has always applied to `ttl_secs`, named. A `call:` mandate's window is
/// held to the same cap where it is verified ([`check_call_mandate`]).
pub const GRANT_TTL_CAP_SECS: u64 = mycelium_core::config::GRANT_TTL_CAP_SECS;

/// A **`call:` mandate** (identity-and-lifecycle I4) is a cancellation handle for one call: the gateway that
/// dispatches the call issues it to itself — its `established_by` is its `holder`, the gateway's `node:` principal
/// (D-6) — with scope `call:{term}`, one scope per call, and the one operation the call performs. Revoking its term
/// stops the work registered under it. It is **not authority a rule can require** (D-1): it travels in its own
/// envelope slot (`cm`, a `PresentedCallMandate`), is
/// verified by [`check_call_mandate`] and never by [`GrantVerifier::check`], and no [`EntitlementTable`] entitles it.
pub const CALL_SCOPE_PREFIX: &str = "call:";

/// The longest term a `call:` mandate may carry, in bytes. The term is one segment of the call's KV keys
/// (`call/{gateway}/{term}/…`) and a receiver holds it for the mandate's window, so it is short and holds no `/`.
pub const CALL_TERM_MAX_BYTES: usize = 64;
const BOUND_ARGS: &str = "bound:args:";
const BOUND_POLICY: &str = "bound:policy:";
const BOUND_RESOURCE: &str = "bound:resource:";

/// What a grant is bound to, read from its signed operations.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct GrantBinding {
    /// Lowercase hex SHA-256 of the canonical arguments the supervisor approved.
    pub arguments_digest: String,
    /// The policy revision the approval was given under, when the issuer knew one.
    pub policy_revision: Option<String>,
}

impl Mandate {
    /// Is this mandate a grant (scope `grant:…`)?
    pub fn is_grant(&self) -> bool {
        self.scope.starts_with(GRANT_SCOPE_PREFIX)
    }

    /// Is this mandate a `call:` mandate (scope `call:…`, identity-and-lifecycle I4) — a gateway's cancellation
    /// handle for one call, see [`CALL_SCOPE_PREFIX`]?
    pub fn is_call(&self) -> bool {
        self.scope.starts_with(CALL_SCOPE_PREFIX)
    }

    /// A grant's binding, when its signed operations carry one. `None` for a mandate that is not a grant, or a
    /// grant with no `bound:args:` entry — which the gateway refuses to issue, so a grant without a binding is one
    /// something else produced.
    pub fn grant_binding(&self) -> Option<GrantBinding> {
        if !self.is_grant() {
            return None;
        }
        let arguments_digest = self.operations.iter().find_map(|o| o.strip_prefix(BOUND_ARGS))?.to_string();
        let policy_revision = self.operations.iter().find_map(|o| o.strip_prefix(BOUND_POLICY)).map(str::to_string);
        Some(GrantBinding { arguments_digest, policy_revision })
    }

    /// The resource the issuer evaluated the grant against (`bound:resource:{resource}`, identity-and-lifecycle I1;
    /// #743's review), when its signed operations carry one — what a revocation evaluates against, so revoking needs
    /// neither the request record nor a live provider. Carried and signed; not checked against a call's resource.
    pub fn grant_resource(&self) -> Option<&str> {
        self.is_grant().then(|| self.operations.iter().find_map(|o| o.strip_prefix(BOUND_RESOURCE))).flatten()
    }

    /// [`grant_operations`](Self::grant_operations), with the resource the issuer evaluated signed beside them.
    pub fn grant_operations_on(permitted: impl Into<String>, arguments_digest_hex: &str, policy_revision: Option<&str>, resource: &str) -> Vec<String> {
        let mut ops = Self::grant_operations(permitted, arguments_digest_hex, policy_revision);
        ops.push(format!("{BOUND_RESOURCE}{resource}"));
        ops
    }

    /// The operations of a grant: the one call it permits, and its binding as signed entries.
    pub fn grant_operations(permitted: impl Into<String>, arguments_digest_hex: &str, policy_revision: Option<&str>) -> Vec<String> {
        let mut ops = vec![permitted.into(), format!("{BOUND_ARGS}{arguments_digest_hex}")];
        if let Some(r) = policy_revision {
            ops.push(format!("{BOUND_POLICY}{r}"));
        }
        ops
    }
}

impl Mandate {
    /// What an establishing authority signs to grant this mandate, as `mandate/grant` in the signing envelope
    /// ([`SignedMandateGrant::sign`]).
    pub fn canonical_bytes(&self) -> Vec<u8> {
        fn lp(out: &mut Vec<u8>, b: &[u8]) {
            out.extend_from_slice(&(b.len() as u32).to_le_bytes());
            out.extend_from_slice(b);
        }
        let mut out = Vec::new();
        lp(&mut out, b"mycelium.mandate/grant/1");
        lp(&mut out, self.holder.as_str().as_bytes());
        lp(&mut out, self.established_by.as_str().as_bytes());
        lp(&mut out, self.purpose.as_bytes());
        lp(&mut out, self.scope.as_bytes());
        out.extend_from_slice(&(self.operations.len() as u32).to_le_bytes());
        for op in &self.operations {
            lp(&mut out, op.as_bytes());
        }
        out.extend_from_slice(&self.epoch.to_le_bytes());
        lp(&mut out, self.term.as_str().as_bytes());
        out.extend_from_slice(&self.valid_from_ms.to_le_bytes());
        out.extend_from_slice(&self.valid_until_ms.to_le_bytes());
        out
    }

    /// SHA-256 over [`canonical_bytes`](Self::canonical_bytes).
    pub fn digest(&self) -> [u8; 32] {
        use sha2::{Digest, Sha256};
        Sha256::digest(self.canonical_bytes()).into()
    }
}

/// A mandate together with its establishing authority's signature.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct SignedMandateGrant {
    /// The appointment.
    pub mandate: Mandate,
    /// `established_by`'s signature over [`Mandate::canonical_bytes`], as `mandate/grant` in the fleet it is for. One base64
    /// string in JSON.
    pub signature: sig::Signature,
}

impl SignedMandateGrant {
    /// `mandate`, granted with `key` for `fleet`: the fleet whose nodes are to accept it (`GossipAgent::fleet_id`). An
    /// authority of several fleets signs once for each.
    pub fn sign(mandate: Mandate, key: &sig::SecretKey, fleet: sig::FleetId) -> Result<Self, sig::SignError> {
        let signature = sig::sign(&sig::domain::MANDATE_GRANT, fleet, key, &mandate.canonical_bytes())?;
        Ok(Self { mandate, signature })
    }

    /// Whether, and under which key, its `established_by` signed it for `fleet`. It says nothing of entitlement, window,
    /// currency or possession: [`GrantVerifier::check`] does.
    pub fn authenticity(&self, fleet: sig::FleetId, members: &impl MemberKeySource, external: &TrustedExternalIssuers) -> Authenticity {
        match IssuerId::new(self.mandate.established_by.as_str()) {
            Some(by) => verify_record_by(&by, &sig::domain::MANDATE_GRANT, fleet, &self.mandate.canonical_bytes(), &self.signature, members, external),
            None => Authenticity::Unverifiable(UnverifiableReason::UntrustedExternal),
        }
    }
}

/// Prove possession of `grant` for one specific `request`, with the holder's `key`, for the `fleet` it is presented in: the
/// signature is `mandate/possession` over [`possession_payload`]. A node proves with its own key through
/// `GossipAgent::prove_possession`, a client through `ClientSigner::prove_possession`.
pub fn prove_possession(grant: &Mandate, request: &[u8], key: &sig::SecretKey, fleet: sig::FleetId) -> Result<sig::Signature, sig::SignError> {
    sig::sign(&sig::domain::MANDATE_POSSESSION, fleet, key, &possession_payload(grant, request))
}

/// What a holder signs to prove possession of `grant` for one specific `request`: the grant's digest, then the request as a
/// `u32` little-endian length and its bytes.
///
/// Binding the request stops a proof made for one presentation being replayed for another.
pub fn possession_payload(grant: &Mandate, request: &[u8]) -> Vec<u8> {
    let mut out = grant.digest().to_vec();
    out.extend_from_slice(&(request.len() as u32).to_le_bytes());
    out.extend_from_slice(request);
    out
}

/// Which authorities a reader accepts as entitled to grant each scope. **Configured**, never
/// inferred: a signature proves who issued a grant, and this table decides whether they may.
#[derive(Clone, Debug, Default)]
pub struct EntitlementTable {
    scopes: BTreeMap<String, BTreeSet<PrincipalId>>,
    /// Grants from **any fleet member** are entitled (adopter-surface X3, second PR): the verifier has already
    /// established the signer is a member whose key this node holds, and issuing was decided by that member's
    /// evaluator; a node that trusts only itself to issue leaves this unset and entitles its own principal.
    fleet_grants: bool,
}

impl EntitlementTable {
    /// No entitlements.
    pub fn new() -> Self {
        Self::default()
    }

    /// Entitle `authority` to grant mandates for `scope`.
    pub fn entitle(&mut self, scope: impl Into<String>, authority: PrincipalId) {
        let scope = scope.into();
        if scope.starts_with(CALL_SCOPE_PREFIX) {
            // Said, not silently accepted: `is_entitled` answers `false` for every `call:` scope.
            tracing::warn!(%scope, %authority, "an entitlement for a call: scope entitles nothing: a call: mandate is a gateway's cancellation handle, verified apart from every table; ignored");
            return;
        }
        self.scopes.entry(scope).or_default().insert(authority);
    }

    /// Is `authority` entitled for `scope`?
    pub fn is_entitled(&self, scope: &str, authority: &PrincipalId) -> bool {
        // A `call:` scope is entitled by nothing (identity-and-lifecycle I4, D-1 and D-6): a `call:` mandate is a
        // gateway's cancellation handle, verified by `check_call_mandate` alone. Refused here, at the one place
        // every `GrantVerifier::check` caller reads, so a table that names a `call:` scope makes no such mandate
        // authority — for a call, a capability advertisement, or an agent's own wait.
        if scope.starts_with(CALL_SCOPE_PREFIX) {
            return false;
        }
        self.scopes.get(scope).is_some_and(|a| a.contains(authority))
            // A grant's scope is its own (`grant:{request}`); the authority entitled for every grant is entitled
            // under the prefix (adopter-surface X3), and with `entitle_grants_from_fleet` every member node is —
            // for a `node:` principal only, which is what a member signs as.
            || (scope.starts_with(GRANT_SCOPE_PREFIX)
                && (self.scopes.get(GRANT_SCOPE_PREFIX).is_some_and(|a| a.contains(authority))
                    || (self.fleet_grants && authority.as_str().starts_with("node:"))))
    }

    /// Entitle `authority` to issue grants (every scope under `grant:`) — the issuing gateway node, as a rule.
    pub fn entitle_grants(&mut self, authority: PrincipalId) {
        self.entitle(GRANT_SCOPE_PREFIX, authority);
    }

    /// Entitle **every fleet member** to issue grants (adopter-surface X3, second PR): a grant signed by a `node:`
    /// principal whose identity key this node holds is entitled, so a supervisor at any gateway of the fleet can
    /// answer an agent here. The signature is still verified against the member's key; this decides only whether a
    /// verified member may issue.
    pub fn entitle_grants_from_fleet(&mut self) {
        self.fleet_grants = true;
    }
}

/// What a reader concluded about a presented grant.
#[non_exhaustive]
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum GrantVerdict {
    /// Issued, entitled, current, and presented by its holder.
    Valid,
    /// The signature does not verify for `established_by` through either admissible path.
    Unverifiable(UnverifiableReason),
    /// Signed under a key its issuer has revoked.
    SignedUnderRevokedKey,
    /// Authentic, but the signer is not entitled for this scope in the reader's table.
    NotEntitled,
    /// Outside its validity window.
    OutOfWindow,
    /// A higher epoch for this scope has been verified.
    Superseded {
        /// The highest epoch this reader holds for the scope.
        held: u64,
    },
    /// Another, different grant for the same scope and epoch has been verified. Neither backs
    /// anything exclusive.
    ConflictingAppointments,
    /// No proof of possession was presented, or it is not the holder's.
    WrongHolder,
}

impl GrantVerdict {
    /// Does this grant back the presenter's authority now?
    pub fn is_valid(&self) -> bool {
        matches!(self, GrantVerdict::Valid)
    }
}

/// A reader's grant checks: its entitlement table, and the highest epoch it has verified per scope.
#[derive(Clone, Debug, Default)]
pub struct GrantVerifier {
    entitlements: EntitlementTable,
    /// scope → (highest verified epoch, the digests verified at that epoch).
    highest: BTreeMap<String, (u64, BTreeSet<[u8; 32]>)>,
}

impl GrantVerifier {
    /// Is `authority` entitled to answer for `scope`, by configuration?
    #[cfg(all(feature = "gateway", feature = "tls"))]
    pub(crate) fn is_entitled(&self, scope: &str, authority: &PrincipalId) -> bool {
        self.entitlements.is_entitled(scope, authority)
    }

    /// A verifier over `entitlements`.
    pub fn new(entitlements: EntitlementTable) -> Self {
        Self { entitlements, highest: BTreeMap::new() }
    }

    /// **Check a presented grant** against the reader's fleet (`GossipAgent::fleet_id`), key view,
    /// entitlement table and retained epochs, at `now_ms`. `possession` is the presenter's proof
    /// ([`prove_possession`]).
    ///
    /// The order is the contract: issuance, entitlement, window, currency, possession. A grant that
    /// is authentic and entitled is recorded against its scope's epoch even if it is then found
    /// superseded or presented by the wrong holder, because it is still evidence of what the
    /// authority appointed.
    #[allow(clippy::too_many_arguments)]
    pub fn check(
        &mut self,
        grant: &SignedMandateGrant,
        request: &[u8],
        possession: Option<&sig::Signature>,
        now: impl Into<Moment>,
        fleet: sig::FleetId,
        members: &impl MemberKeySource,
        external: &TrustedExternalIssuers,
    ) -> GrantVerdict {
        let now = now.into();
        let m = &grant.mandate;
        match grant.authenticity(fleet, members, external) {
            Authenticity::Current { .. } => {}
            Authenticity::Revoked { .. } => return GrantVerdict::SignedUnderRevokedKey,
            Authenticity::Retired { until_ms, .. } => return GrantVerdict::Unverifiable(UnverifiableReason::AfterKeyEnded { until_ms }),
            Authenticity::Unverifiable(r) => return GrantVerdict::Unverifiable(r),
        }
        if !self.entitlements.is_entitled(&m.scope, &m.established_by) {
            return GrantVerdict::NotEntitled;
        }
        if !m.is_current(now) {
            return GrantVerdict::OutOfWindow;
        }

        // A grant's scope is its own, one appointment by construction: the per-scope epoch and conflict bookkeeping
        // would only grow with every grant issued, so it is not kept for them (adopter-surface X3).
        if !m.is_grant() {
            let digest = m.digest();
            let entry = self.highest.entry(m.scope.clone()).or_insert((m.epoch, BTreeSet::new()));
            if m.epoch > entry.0 {
                *entry = (m.epoch, BTreeSet::new());
            }
            if m.epoch < entry.0 {
                return GrantVerdict::Superseded { held: entry.0 };
            }
            entry.1.insert(digest);
            if entry.1.len() > 1 {
                return GrantVerdict::ConflictingAppointments;
            }
        }

        let Some(proof) = possession else { return GrantVerdict::WrongHolder };
        let Some(holder) = IssuerId::new(m.holder.as_str()) else { return GrantVerdict::WrongHolder };
        let payload = possession_payload(m, request);
        match verify_record_by(&holder, &sig::domain::MANDATE_POSSESSION, fleet, &payload, proof, members, external) {
            Authenticity::Current { .. } => GrantVerdict::Valid,
            // A client holder (identity-and-lifecycle I1) proves possession by its current client key — the one place a
            // client key is read.
            _ if !holder.claims_member_namespace() && external.verify_client(&holder, fleet, &payload, proof) => GrantVerdict::Valid,
            _ => GrantVerdict::WrongHolder,
        }
    }
}

/// **Check a presented `call:` mandate** (identity-and-lifecycle I4, D-6) for the gateway whose envelope carried
/// it, in `fleet`, this node's. `gateway` is that gateway's principal, `node:{via}` — established by the receiver from the frame's verified
/// sender, never from the mandate. The order is [`GrantVerifier::check`]'s, with **entitlement replaced by the
/// issuer rule**: no table entitles a `call:` scope; the mandate counts only when its `established_by` and its
/// `holder` are both `gateway`. So a member cannot issue one for another gateway's call, and
/// [`EntitlementTable::entitle_grants_from_fleet`] does not reach it.
///
/// 1. **Shape.** The scope is `call:{term}`: one scope per call, so a call's records are found from its term. The
///    term is not empty, at most [`CALL_TERM_MAX_BYTES`] and holds no `/`: it is one segment of the call's keys.
/// 2. **The issuer rule.** `established_by == holder == gateway`, a `node:` principal in its node's canonical
///    spelling — else [`GrantVerdict::NotEntitled`].
/// 3. **Issuance.** The signature verifies under a current key of that member.
/// 4. **Window.** Inside it at `now_ms`, and no longer than [`GRANT_TTL_CAP_SECS`] — a receiver holds a `call:`
///    scope's records until its window ends, so an unbounded window would be unbounded memory.
/// 5. **Possession.** The gateway's proof ([`prove_possession`]).
///
/// Nothing is retained: a `call:` scope is one appointment by construction, as a grant's is.
#[allow(clippy::too_many_arguments)]
pub fn check_call_mandate(
    grant: &SignedMandateGrant,
    gateway: &str,
    request: &[u8],
    possession: &sig::Signature,
    now: impl Into<Moment>,
    fleet: sig::FleetId,
    members: &impl MemberKeySource,
    external: &TrustedExternalIssuers,
) -> GrantVerdict {
    let now = now.into();
    let m = &grant.mandate;
    let term = m.term.as_str();
    if term.is_empty() || term.len() > CALL_TERM_MAX_BYTES || term.contains('/') {
        return GrantVerdict::NotEntitled;
    }
    if m.scope.strip_prefix(CALL_SCOPE_PREFIX) != Some(term) {
        return GrantVerdict::NotEntitled;
    }
    if !gateway.starts_with("node:") || m.established_by.as_str() != gateway || m.holder.as_str() != gateway {
        return GrantVerdict::NotEntitled;
    }
    let Some(issuer) = IssuerId::new(gateway) else {
        return GrantVerdict::Unverifiable(UnverifiableReason::UntrustedExternal);
    };
    // The principal is the **canonical** name of the node it parses to (#775's confirm round). One node has many
    // spellings — `node:[::1]:7603`, `node:[0:0:0:0:0:0:0:1]:7603` — which all verify under its one key; taken as
    // written, each would be a gateway of its own to the per-gateway cap and would name a different KV key, where
    // the cancel is never found.
    if issuer.member_node().is_none_or(|node| format!("node:{node}") != gateway) {
        return GrantVerdict::NotEntitled;
    }
    match grant.authenticity(fleet, members, external) {
        Authenticity::Current { .. } => {}
        Authenticity::Revoked { .. } => return GrantVerdict::SignedUnderRevokedKey,
        Authenticity::Retired { until_ms, .. } => return GrantVerdict::Unverifiable(UnverifiableReason::AfterKeyEnded { until_ms }),
        Authenticity::Unverifiable(r) => return GrantVerdict::Unverifiable(r),
    }
    if !m.is_current(now) || m.valid_until_ms.saturating_sub(m.valid_from_ms) > GRANT_TTL_CAP_SECS * 1_000 {
        return GrantVerdict::OutOfWindow;
    }
    match verify_record_by(&issuer, &sig::domain::MANDATE_POSSESSION, fleet, &possession_payload(m, request), possession, members, external) {
        Authenticity::Current { .. } => GrantVerdict::Valid,
        _ => GrantVerdict::WrongHolder,
    }
}

#[cfg(test)]
pub(crate) mod tests {
    use super::*;
    use crate::mandate::test_sign::{self, FLEET};
    use crate::knowledge::issuer::MemberKeys;
    use crate::mandate::TermId;
    use crate::node_id::NodeId;
    use ed25519_dalek::SigningKey;
    use std::collections::HashMap;

    pub(crate) struct World {
        pub(crate) authority: SigningKey,
        pub(crate) holder: SigningKey,
        pub(crate) holder_node: NodeId,
        pub(crate) members: HashMap<NodeId, MemberKeys>,
        pub(crate) external: TrustedExternalIssuers,
    }

    pub(crate) fn world() -> World {
        let authority = SigningKey::from_bytes(&[31u8; 32]);
        let holder = SigningKey::from_bytes(&[32u8; 32]);
        let holder_node = NodeId::new("127.0.0.1", 7501).unwrap();
        let members = HashMap::from([(
            holder_node.clone(),
            MemberKeys { retained: vec![holder.verifying_key().to_bytes()], ..Default::default() },
        )]);
        let mut external = TrustedExternalIssuers::new();
        external.trust(IssuerId::new("operator:acme").unwrap(), authority.verifying_key().to_bytes()).unwrap();
        World { authority, holder, holder_node, members, external }
    }

    pub(crate) fn mandate(w: &World, scope: &str, ops: &[&str], epoch: u64) -> Mandate {
        Mandate {
            holder: PrincipalId::new(IssuerId::for_node(&w.holder_node).as_str()).unwrap(),
            established_by: PrincipalId::new("operator:acme").unwrap(),
            purpose: "serve the fleet".into(),
            scope: scope.into(),
            operations: ops.iter().map(|o| o.to_string()).collect(),
            epoch,
            term: TermId::new("t1").unwrap(),
            valid_from_ms: 0,
            valid_until_ms: 10_000,
        }
    }

    pub(crate) fn grant(w: &World, m: Mandate) -> SignedMandateGrant {
        test_sign::grant(&w.authority, m, FLEET)
    }

    pub(crate) fn possess(key: &SigningKey, m: &Mandate, request: &[u8]) -> sig::Signature {
        crate::mandate::test_sign::possession(key, m, request, FLEET)
    }

    pub(crate) fn verifier(scope: &str) -> GrantVerifier {
        let mut t = EntitlementTable::new();
        t.entitle(scope, PrincipalId::new("operator:acme").unwrap());
        GrantVerifier::new(t)
    }

    #[test]
    fn a_grant_issued_entitled_current_and_possessed_is_valid() {
        let w = world();
        let g = grant(&w, mandate(&w, "cap/fleet", &["serve:tools/search"], 1));
        let p = possess(&w.holder, &g.mandate, b"req");
        assert_eq!(verifier("cap/fleet").check(&g, b"req", Some(&p), 1_000, FLEET, &w.members, &w.external), GrantVerdict::Valid);
    }

    /// An altered operation list no longer verifies: the signature covers the enumerated operations.
    #[test]
    fn an_altered_operation_list_fails() {
        let w = world();
        let mut g = grant(&w, mandate(&w, "cap/fleet", &["serve:tools/search"], 1));
        g.mandate.operations.push("serve:tools/admin".into());
        let p = possess(&w.holder, &g.mandate, b"req");
        assert_eq!(
            verifier("cap/fleet").check(&g, b"req", Some(&p), 1_000, FLEET, &w.members, &w.external),
            GrantVerdict::Unverifiable(UnverifiableReason::BadSignature)
        );
    }

    #[test]
    fn an_expired_grant_fails() {
        let w = world();
        let g = grant(&w, mandate(&w, "cap/fleet", &["serve:x/y"], 1));
        let p = possess(&w.holder, &g.mandate, b"req");
        assert_eq!(verifier("cap/fleet").check(&g, b"req", Some(&p), 20_000, FLEET, &w.members, &w.external), GrantVerdict::OutOfWindow);
    }

    /// **A signature proves who issued it, not that they may.** An authentic grant from an authority
    /// not entitled for the scope is refused.
    #[test]
    fn an_authentic_grant_from_a_non_entitled_authority_fails() {
        let w = world();
        let g = grant(&w, mandate(&w, "cap/other-scope", &["serve:x/y"], 1));
        let p = possess(&w.holder, &g.mandate, b"req");
        assert_eq!(verifier("cap/fleet").check(&g, b"req", Some(&p), 1_000, FLEET, &w.members, &w.external), GrantVerdict::NotEntitled);
    }

    /// A grant presented by someone other than its holder is refused, and a possession proof made for
    /// one request does not carry to another.
    #[test]
    fn a_grant_presented_by_the_wrong_holder_fails() {
        let w = world();
        let g = grant(&w, mandate(&w, "cap/fleet", &["serve:x/y"], 1));
        let impostor = SigningKey::from_bytes(&[99u8; 32]);
        let mut v = verifier("cap/fleet");
        assert_eq!(v.check(&g, b"req", Some(&possess(&impostor, &g.mandate, b"req")), 1_000, FLEET, &w.members, &w.external), GrantVerdict::WrongHolder);
        assert_eq!(v.check(&g, b"req", None, 1_000, FLEET, &w.members, &w.external), GrantVerdict::WrongHolder);
        let other_request = possess(&w.holder, &g.mandate, b"a different request");
        assert_eq!(v.check(&g, b"req", Some(&other_request), 1_000, FLEET, &w.members, &w.external), GrantVerdict::WrongHolder);
    }

    #[test]
    fn a_superseded_grant_fails() {
        let w = world();
        let mut v = verifier("cap/fleet");
        let newer = grant(&w, mandate(&w, "cap/fleet", &["serve:x/y"], 2));
        let older = grant(&w, mandate(&w, "cap/fleet", &["serve:x/y"], 1));
        assert!(v.check(&newer, b"r", Some(&possess(&w.holder, &newer.mandate, b"r")), 1_000, FLEET, &w.members, &w.external).is_valid());
        assert_eq!(
            v.check(&older, b"r", Some(&possess(&w.holder, &older.mandate, b"r")), 1_000, FLEET, &w.members, &w.external),
            GrantVerdict::Superseded { held: 2 }
        );
    }

    /// Two different grants at the same scope and epoch: neither backs anything, and it is reported.
    #[test]
    fn conflicting_equal_epoch_grants_back_nothing() {
        let w = world();
        let mut v = verifier("cap/fleet");
        let a = grant(&w, mandate(&w, "cap/fleet", &["serve:x/y"], 3));
        let b = grant(&w, mandate(&w, "cap/fleet", &["serve:x/z"], 3));
        assert!(v.check(&a, b"r", Some(&possess(&w.holder, &a.mandate, b"r")), 1_000, FLEET, &w.members, &w.external).is_valid());
        assert_eq!(
            v.check(&b, b"r", Some(&possess(&w.holder, &b.mandate, b"r")), 1_000, FLEET, &w.members, &w.external),
            GrantVerdict::ConflictingAppointments
        );
    }

    /// A grant from a **member** authority whose signing key has since been validly revoked carries
    /// no present authority.
    #[test]
    fn a_grant_signed_under_a_revoked_member_key_fails() {
        let w = world();
        let auth_key = SigningKey::from_bytes(&[34u8; 32]);
        let auth_node = NodeId::new("127.0.0.1", 7502).unwrap();
        let mut members = w.members.clone();
        let pk = auth_key.verifying_key().to_bytes();
        members.insert(auth_node.clone(), MemberKeys { retained: vec![pk], revoked: [pk].into_iter().collect(), ..Default::default() });
        let mut m = mandate(&w, "cap/fleet", &["serve:x/y"], 1);
        m.established_by = PrincipalId::new(IssuerId::for_node(&auth_node).as_str()).unwrap();
        let g = test_sign::grant(&auth_key, m, FLEET);
        let mut t = EntitlementTable::new();
        t.entitle("cap/fleet", g.mandate.established_by.clone());
        assert_eq!(
            GrantVerifier::new(t).check(&g, b"r", Some(&possess(&w.holder, &g.mandate, b"r")), 1_000, FLEET, &members, &w.external),
            GrantVerdict::SignedUnderRevokedKey
        );
    }

    #[test]
    fn a_grant_signed_under_a_key_the_reader_does_not_hold_fails() {
        let mut w = world();
        let mut ext = TrustedExternalIssuers::new();
        let other = SigningKey::from_bytes(&[33u8; 32]);
        ext.trust(IssuerId::new("operator:acme").unwrap(), other.verifying_key().to_bytes()).unwrap();
        w.external = ext;
        let g = grant(&w, mandate(&w, "cap/fleet", &["serve:x/y"], 1));
        assert_eq!(
            verifier("cap/fleet").check(&g, b"r", Some(&possess(&w.holder, &g.mandate, b"r")), 1_000, FLEET, &w.members, &w.external),
            GrantVerdict::Unverifiable(UnverifiableReason::BadSignature),
            "a key the reader does not hold for the authority does not verify"
        );
    }

    /// X3: a grant's binding rides in its signed operations and reads back; a mandate that is not a grant has none;
    /// the entitlement for every grant is under the prefix; the verifier keeps no per-scope epoch for grants, so two
    /// grants at epoch 1 in their own scopes are both valid where two appointments in one scope would conflict.
    #[test]
    fn a_grant_binds_in_its_signed_operations_and_two_grants_never_conflict() {
        let ops = Mandate::grant_operations("tools/call:tool:deploy", &"ab".repeat(32), Some("rev-9"));
        assert_eq!(ops.len(), 3);
        let mk = |scope: &str, term: &str| Mandate {
            holder: PrincipalId::new("token:gw/agent-1").unwrap(),
            established_by: PrincipalId::new("operator:acme").unwrap(),
            purpose: "grant issued by oidc:idp/alice for request r1".into(),
            scope: scope.into(),
            operations: ops.clone(),
            epoch: 1,
            term: TermId::new(term).unwrap(),
            valid_from_ms: 0,
            valid_until_ms: 10_000,
        };
        let g = mk("grant:r1", "r1");
        assert!(g.is_grant());
        let b = g.grant_binding().unwrap();
        assert_eq!((b.arguments_digest.as_str(), b.policy_revision.as_deref()), ("ab".repeat(32).as_str(), Some("rev-9")));
        assert!(g.permits("tools/call:tool:deploy") && !g.permits("bound:args:x"));
        let plain = mk("depot", "t1");
        assert!(!plain.is_grant() && plain.grant_binding().is_none());

        let mut t = EntitlementTable::new();
        let issuer = PrincipalId::new("operator:acme").unwrap();
        t.entitle_grants(issuer.clone());
        assert!(t.is_entitled("grant:r1", &issuer) && t.is_entitled("grant:anything", &issuer));
        assert!(!t.is_entitled("depot", &issuer), "the grant entitlement is for grants only");

        // The verifier: two grants in their own scopes, one epoch, both valid; two appointments in one scope conflict.
        let authority = SigningKey::from_bytes(&[7u8; 32]);
        let holder = SigningKey::from_bytes(&[8u8; 32]);
        let mut ext = TrustedExternalIssuers::new();
        ext.trust(IssuerId::new("operator:acme").unwrap(), authority.verifying_key().to_bytes()).unwrap();
        ext.trust(IssuerId::new("token:gw/agent-1").unwrap(), holder.verifying_key().to_bytes()).unwrap();
        let members: HashMap<NodeId, MemberKeys> = HashMap::new();
        let mut v = GrantVerifier::new(t);
        let sign = |m: &Mandate| test_sign::grant(&authority, m.clone(), FLEET);
        let proof = |m: &Mandate| possess(&holder, m, b"req");
        let g1 = mk("grant:r1", "r1");
        let g2 = mk("grant:r2", "r2");
        assert_eq!(v.check(&sign(&g1), b"req", Some(&proof(&g1)), 5_000, FLEET, &members, &ext), GrantVerdict::Valid);
        assert_eq!(v.check(&sign(&g2), b"req", Some(&proof(&g2)), 5_000, FLEET, &members, &ext), GrantVerdict::Valid, "a second grant is its own appointment");
        assert!(v.highest.is_empty(), "no per-scope epoch is kept for grants");
        assert_eq!(v.check(&sign(&g1), b"req", Some(&proof(&g1)), 10_001, FLEET, &members, &ext), GrantVerdict::OutOfWindow, "a grant expires");
    }

    /// **What a possession proof signs is what the vectors state**, made without this code.
    #[test]
    fn a_possession_proofs_payload_is_the_vectors() {
        let file: serde_json::Value = serde_json::from_str(include_str!("../../tests/fixtures/sig-v3/mandate__possession.json")).unwrap();
        for vector in file["vectors"].as_array().unwrap() {
            let grant: Mandate = serde_json::from_value(vector["states"]["grant"].clone()).unwrap();
            let request = vector["states"]["request_hex"].as_str().unwrap();
            let request: Vec<u8> = (0..request.len()).step_by(2).map(|i| u8::from_str_radix(&request[i..i + 2], 16).unwrap()).collect();
            let ours: String = possession_payload(&grant, &request).iter().map(|b| format!("{b:02x}")).collect();
            assert_eq!(ours, vector["payload_hex"].as_str().unwrap());
        }
    }

    /// **A possession proof counts in the fleet it was made for, and as one**: a member's of a grant, a client's of a grant,
    /// and a gateway's of its own `call:` mandate.
    #[test]
    fn a_possession_proof_of_another_fleet_or_kind_proves_nothing() {
        let w = world();
        let elsewhere = sig::FleetId::from_bytes([2; 32]).unwrap();
        let other_kind = |key: &SigningKey, m: &Mandate| sig::sign(&sig::domain::MANDATE_GRANT, FLEET, &sig::SecretKey::ed25519(key), &possession_payload(m, b"r")).unwrap();
        let proofs = |key: &SigningKey, m: &Mandate| [possess(key, m, b"r"), test_sign::possession(key, m, b"r", elsewhere), other_kind(key, m)];
        let refused = [GrantVerdict::Valid, GrantVerdict::WrongHolder, GrantVerdict::WrongHolder];

        let member = grant(&w, mandate(&w, "cap/fleet", &["serve:x/y"], 1));
        let check = |g: &SignedMandateGrant, proof: &sig::Signature, external: &TrustedExternalIssuers| verifier("cap/fleet").check(g, b"r", Some(proof), 1_000, FLEET, &w.members, external);
        assert_eq!(proofs(&w.holder, &member.mandate).map(|p| check(&member, &p, &w.external)), refused, "a member's");

        let (key, mut external) = (SigningKey::from_bytes(&[44u8; 32]), w.external.clone());
        external.set_client_key(IssuerId::new("token:fleet/forecaster").unwrap(), 1, key.verifying_key().to_bytes()).unwrap();
        let mut m = mandate(&w, "cap/fleet", &["serve:x/y"], 1);
        m.holder = PrincipalId::new("token:fleet/forecaster").unwrap();
        let client = grant(&w, m);
        assert_eq!(proofs(&key, &client.mandate).map(|p| check(&client, &p, &external)), refused, "a client's");

        let gateway = IssuerId::for_node(&w.holder_node).as_str().to_string();
        let mut call = mandate(&w, "call:c1", &[], 1);
        (call.established_by, call.term) = (PrincipalId::new(&gateway).unwrap(), TermId::new("c1").unwrap());
        let signed = test_sign::grant(&w.holder, call.clone(), FLEET);
        assert_eq!(proofs(&w.holder, &call).map(|p| check_call_mandate(&signed, &gateway, b"r", &p, 1_000, FLEET, &w.members, &w.external)), refused, "a gateway's");
    }

    /// **What a grant and a checkpoint sign is what the vectors state**, made without this code.
    #[test]
    fn a_grants_and_a_checkpoints_payload_are_the_vectors() {
        use crate::mandate::authority::RevocationCheckpoint;
        let grants = include_str!("../../tests/fixtures/sig-v3/mandate__grant.json");
        let checkpoints = include_str!("../../tests/fixtures/sig-v3/mandate__checkpoint.json");
        let mandate = |states| serde_json::from_value::<Mandate>(states).unwrap().canonical_bytes();
        let checkpoint = |states| serde_json::from_value::<RevocationCheckpoint>(states).unwrap().canonical_bytes();
        for (file, payload) in [(grants, &mandate as &dyn Fn(serde_json::Value) -> Vec<u8>), (checkpoints, &checkpoint)] {
            let file: serde_json::Value = serde_json::from_str(file).unwrap();
            for vector in file["vectors"].as_array().unwrap() {
                let ours: String = payload(vector["states"].clone()).iter().map(|b| format!("{b:02x}")).collect();
                assert_eq!(ours, vector["payload_hex"].as_str().unwrap(), "{}", file["domain"]);
            }
        }
    }

    /// **A grant, a `call:` mandate and a checkpoint count in the fleet they were signed for, and as what they were signed
    /// as.** One authority can serve two fleets with one key, and two fleets can have a node of one name and key: what is
    /// signed for the first establishes nothing, and revokes nothing, in the second. Nor does a grant's signature made as a
    /// checkpoint's, or in the form that states no fleet, which does not even read.
    ///
    /// Seen failing first: the other fleet's grant, `call:` mandate and checkpoint each counted.
    #[test]
    fn a_grant_and_a_checkpoint_of_another_fleet_count_for_nothing() {
        use crate::mandate::authority::{CheckpointOffer, ClockModel, FreshnessPolicy, RevocationCheckpoint, RevocationView, SignedRevocationCheckpoint};
        let w = world();
        let elsewhere = sig::FleetId::from_bytes([2; 32]).unwrap();
        let unverifiable = GrantVerdict::Unverifiable(UnverifiableReason::BadSignature);

        let m = mandate(&w, "cap/fleet", &["serve:x/y"], 1);
        let proof = possess(&w.holder, &m, b"r");
        let verdict = |g: &SignedMandateGrant| verifier("cap/fleet").check(g, b"r", Some(&proof), 1_000, FLEET, &w.members, &w.external);
        let as_checkpoint = sig::sign(&sig::domain::MANDATE_CHECKPOINT, FLEET, &sig::SecretKey::ed25519(&w.authority), &m.canonical_bytes()).unwrap();
        let grants = [
            verdict(&test_sign::grant(&w.authority, m.clone(), FLEET)),
            verdict(&test_sign::grant(&w.authority, m.clone(), elsewhere)),
            verdict(&SignedMandateGrant { mandate: m.clone(), signature: as_checkpoint }),
        ];
        assert_eq!(grants, [GrantVerdict::Valid, unverifiable.clone(), unverifiable.clone()], "a grant: for this fleet, for another, signed as a checkpoint");
        let bare = sig::forge::raw(&sig::SecretKey::ed25519(&w.authority), &m.canonical_bytes());
        for old in [serde_json::json!(bare), base64::Engine::encode(&base64::engine::general_purpose::STANDARD, bare).into()] {
            assert!(serde_json::from_value::<SignedMandateGrant>(serde_json::json!({ "mandate": m, "signature": old })).is_err(), "a signature with no fleet reads");
        }

        // The holder is a node; as a gateway, it issues a `call:` mandate to itself.
        let gateway = IssuerId::for_node(&w.holder_node).as_str().to_string();
        let mut call = mandate(&w, "call:c1", &[], 1);
        call.established_by = PrincipalId::new(&gateway).unwrap();
        call.term = TermId::new("c1").unwrap();
        let proof = possess(&w.holder, &call, b"r");
        let calls = [FLEET, elsewhere].map(|f| check_call_mandate(&test_sign::grant(&w.holder, call.clone(), f), &gateway, b"r", &proof, 1_000, FLEET, &w.members, &w.external));
        assert_eq!(calls, [GrantVerdict::Valid, unverifiable], "a call: mandate");

        let revoking = RevocationCheckpoint {
            authority: PrincipalId::new("operator:acme").unwrap(),
            scope: "cap/fleet".into(),
            seq: 1,
            issued_at_ms: 1_000,
            revoked: std::iter::once(TermId::new("t1").unwrap()).collect(),
        };
        let policy = FreshnessPolicy { freshness_ms: 10_000, interval_ms: 4_000, delivery_ms: 1_000 };
        let offers = [FLEET, elsewhere].map(|f| {
            let signed: SignedRevocationCheckpoint = test_sign::checkpoint(&w.authority, revoking.clone(), f);
            RevocationView::new().offer(&signed, &policy, ClockModel { skew_ms: 100 }, 1_000, FLEET, &w.members, &w.external)
        });
        assert_eq!(offers, [CheckpointOffer::Accepted, CheckpointOffer::Unverifiable(UnverifiableReason::BadSignature)], "a checkpoint");
    }
}
