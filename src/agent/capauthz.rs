//! Gossip-level capability authorization (WS-D / M6 · D4–D5) — **enforce at resolve, detect at
//! write**.
//!
//! The v1.x RBAC subset (WS1) enforces at the gateway + the `sys/` tripwire. M6 extends enforcement
//! to **resolve time** on gossiped capabilities: a cluster policy says "only advertisers holding
//! role R may provide `ns/name`", and every resolver **routes around** an advertiser whose
//! *signed* role does not satisfy it — node-locally, emergently, with no admission coordinator.
//! Every door reads one gate, `capability_ops::AuthzRead` (ER35 PR B): `resolve`, the gateway's
//! lookups, `/a2a` and its card, sharding, the requirement paths, wiring and wired dispatch (a group's
//! contributors too), demand, `watch_capabilities`, the membership governor's eligibility (this
//! node's own included) and the coverage-gap detector. **Only a policy signed by a configured
//! capauthz authority reaches them** ([`read_policy`], `with_capauthz_authorities`): any other —
//! unsigned, signed by a member's own key, future-dated, or on a node with no authorities
//! configured (the default) — applies at `resolve` only, as before, and is counted
//! (`cap_authz_unsigned_policies`). `/mcp` tools are outside capauthz: an
//! MCP tool is not a `cap/` advertisement.
//!
//! The advertisement still propagates per LWW (Core Principle 4 — never a Layer I write guard); the
//! resolver simply declines to *act* on it and bumps a tripwire counter
//! ([`SystemStats::cap_authz_violations`](super::SystemStats::cap_authz_violations)), the same
//! detection-not-prevention posture as `commit_conflicts` / `sys_namespace_violations`.
//!
//! The policy is a plain KV entry at `sys/capauthz/{ns}/{name}` (operator-set in D4; D6 distributes
//! it via consensus so every resolver enforces the *same* policy — consensus carries the policy, it
//! is not an admission coordinator). No policy entry ⇒ open (backward-compatible).

use serde::{Deserialize, Serialize};

use crate::node_id::NodeId;
use super::TaskCtx;

/// KV namespace for capability-authorization policy: `sys/capauthz/{ns}/{name}`.
pub const CAPAUTHZ_PREFIX: &str = "sys/capauthz/";

/// KV key for the policy governing who may provide `ns/name`.
pub fn capauthz_key(ns: &str, name: &str) -> String {
    format!("{CAPAUTHZ_PREFIX}{ns}/{name}")
}

/// The policy for one `ns/name`: an **any-of** list of roles an advertiser must hold to be admitted
/// by resolvers. Empty ⇒ open (treated as no policy).
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize, Default)]
pub struct CapAuthzPolicy {
    pub required_roles: Vec<String>,
}

impl CapAuthzPolicy {
    pub(crate) fn encode(&self) -> bytes::Bytes {
        bytes::Bytes::from(mycelium_core::serde_fixint::to_vec(self).unwrap_or_default())
    }
    pub(crate) fn decode(bytes: &[u8]) -> Option<Self> {
        mycelium_core::serde_fixint::from_slice(bytes).ok()
    }
}

/// The prefix of a **signed** policy record (ER35 PR B). A legacy record is a bare [`CapAuthzPolicy`]; its fixed-int
/// encoding starts with a little-endian `u64` length, which these bytes are not.
const SIGNED_POLICY_MAGIC: &[u8; 6] = b"MCAZS2";

/// What a signed policy's signature covers: the path it was written under, the roles, the **issuer** (a configured
/// capauthz authority, [`crate::capability::CapAuthzAuthorities`]) and when. Binding the path means a signed record
/// copied to another `sys/capauthz/` key does not verify there.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct CapAuthzPolicyBody {
    pub ns:             String,
    pub name:           String,
    pub required_roles: Vec<String>,
    pub issuer:         crate::knowledge::IssuerId,
    pub issued_at_ms:   u64,
}

impl CapAuthzPolicyBody {
    /// The bytes the issuer signs: a domain tag, then the body.
    pub fn canonical_bytes(&self) -> Vec<u8> {
        let mut out = b"mycelium.capauthz/policy/1\0".to_vec();
        out.extend(mycelium_core::serde_fixint::to_vec(self).unwrap_or_default());
        out
    }
}

#[derive(Clone, Debug, Serialize, Deserialize)]
struct SignedPolicy {
    body: CapAuthzPolicyBody,
    sig:  Vec<u8>,
}

/// The record for a policy signed by `body.issuer` with `sig` over [`CapAuthzPolicyBody::canonical_bytes`].
pub(crate) fn signed_record(body: CapAuthzPolicyBody, sig: Vec<u8>) -> bytes::Bytes {
    let mut out = SIGNED_POLICY_MAGIC.to_vec();
    out.extend(mycelium_core::serde_fixint::to_vec(&SignedPolicy { body, sig }).unwrap_or_default());
    bytes::Bytes::from(out)
}

/// The policy record `set_capability_authz` writes: **signed as a configured capauthz authority where this node holds
/// that authority's key** — an authority that is this node's own member issuer (`member:{this node}`), signed with
/// its `tls` key — and otherwise the legacy unsigned record, which applies at `resolve` only, as before ([`read_policy`]).
/// An operator holding an external authority's key signs with `GossipAgent::set_capability_authz_signed`.
pub(crate) fn policy_record(ctx: &TaskCtx, ns: &str, name: &str, roles: Vec<String>) -> bytes::Bytes {
    let own = crate::knowledge::IssuerId::for_node(&ctx.node_id);
    let signs_as_authority = ctx.capauthz_authorities.get().is_some_and(|a| a.contains(&own));
    match (signs_as_authority, ctx.tls.get()) {
        (true, Some(tls)) => {
            let body = CapAuthzPolicyBody {
                ns: ns.to_string(), name: name.to_string(), required_roles: roles, issuer: own,
                issued_at_ms: mycelium_core::sim_seam::wall_now_ms(),
            };
            let sig = crate::tls::sign_bytes(&tls.signing_key(), &body.canonical_bytes()).to_vec();
            signed_record(body, sig)
        }
        _ => CapAuthzPolicy { required_roles: roles }.encode(),
    }
}

/// Set (or, with an empty `roles`, effectively open) the authorization policy for `ns/name`. Writes
/// `sys/capauthz/{ns}/{name}` ([`policy_record`]); gossips to every node, which then enforces it — a policy verified
/// as a configured authority's at every resolver door, any other at `resolve` only ([`read_policy`]).
pub(crate) fn set_policy(ctx: &TaskCtx, ns: &str, name: &str, roles: Vec<String>) -> bool {
    mycelium_core::kv_handle::KvHandle::from_core(std::sync::Arc::clone(&ctx.core))
        .set(capauthz_key(ns, name), policy_record(ctx, ns, name, roles))
}

/// A `sys/capauthz/{ns}/{name}` record as a reader judges it.
#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) enum PolicyRead {
    /// No record, an undecodable one, or no roles: open.
    Open,
    /// Signed by one of **this node's configured capauthz authorities** (`with_capauthz_authorities`), verifying
    /// through configured keys only as `Authenticity::Current`, for this path, and not dated beyond the clock-drift
    /// bound. Applied at every resolver door.
    Verified(Vec<String>),
    /// Anything else with roles: a legacy unsigned record; one signed by an issuer this node has not configured as a
    /// capauthz authority — an ordinary member's own key included; a bad signature or path; one dated in the future
    /// past the drift bound; or any policy on a node with no authorities configured. Applied at `resolve` /
    /// `resolve_for_caller` only — exactly what main applies — and counted (`cap_authz_unsigned_policies`) at a
    /// caller-facing door.
    Unverified(Vec<String>),
}

/// How far ahead of this node's wall clock a policy's `issued_at_ms` may run (the configured `max_clock_drift_ms`,
/// else 300 s, as client certificates read it).
fn skew_ms(ctx: &TaskCtx) -> u64 {
    match ctx.config.max_clock_drift_ms {
        0 => 300_000,
        d => d,
    }
}

/// Read and judge the policy for `ns/name` (owner-signed-records rule: a security-bearing record is verified at read,
/// against an authority the reader is configured to trust — never against whoever wrote it; a record that does not
/// verify does not widen its reach).
pub(crate) fn read_policy(ctx: &TaskCtx, ns: &str, name: &str) -> PolicyRead {
    let Some(bytes) = mycelium_core::kv_handle::KvHandle::from_core(std::sync::Arc::clone(&ctx.core))
        .get(&capauthz_key(ns, name))
    else {
        return PolicyRead::Open;
    };
    if let Some(rest) = bytes.strip_prefix(SIGNED_POLICY_MAGIC.as_slice()) {
        let Some(signed) = mycelium_core::serde_fixint::from_slice::<SignedPolicy>(rest).ok() else {
            return PolicyRead::Open;
        };
        let roles = signed.body.required_roles.clone();
        if roles.is_empty() {
            return PolicyRead::Open;
        }
        let in_time = signed.body.issued_at_ms <= mycelium_core::sim_seam::wall_now_ms().saturating_add(skew_ms(ctx));
        let verified = in_time && signed.body.ns == ns && signed.body.name == name
            && ctx.capauthz_authorities.get().is_some_and(|a| {
                let members = super::knowledge_keys::member_keys_of(ctx);
                a.verify(&signed.body.issuer, &signed.body.canonical_bytes(), &signed.sig, &members)
            });
        return if verified { PolicyRead::Verified(roles) } else { PolicyRead::Unverified(roles) };
    }
    match CapAuthzPolicy::decode(&bytes) {
        Some(p) if !p.required_roles.is_empty() => PolicyRead::Unverified(p.required_roles),
        _ => PolicyRead::Open,
    }
}

/// Is `advertiser` authorized to provide a capability requiring one of `required` roles? `true` iff
/// it holds (via a **signature-verified** role claim — `sys/role/{advertiser}` checked against the
/// retained-and-non-revoked key set) at least one required role. A forged or revoked-key-signed role
/// claim reads back as no roles, so it does not satisfy the policy.
pub(crate) fn advertiser_authorized(ctx: &TaskCtx, advertiser: &NodeId, required: &[String]) -> bool {
    let Some(bytes) = mycelium_core::kv_handle::KvHandle::from_core(std::sync::Arc::clone(&ctx.core))
        .get(&super::rbac::role_key(advertiser))
    else {
        return false;
    };
    // Verify the role claim against the advertiser's known (retained, non-revoked) keys — the same
    // path `roles_of` uses, so revocation (D1) and forgery rejection apply here too.
    let claim = super::helpers::known_verifying_keys(ctx, advertiser)
        .iter()
        .find_map(|vk| super::rbac::verified_roles(&bytes, advertiser, vk));
    match claim {
        Some(c) => required.iter().any(|r| c.has_role(r)),
        None => false,
    }
}

/// A signed policy record built with an explicit key and issuer — for tests.
#[cfg(test)]
pub(crate) fn signed_record_for_tests(
    ns: &str, name: &str, roles: Vec<String>, issuer: &str, issued_at_ms: u64, key: &ed25519_dalek::SigningKey,
) -> bytes::Bytes {
    let body = CapAuthzPolicyBody {
        ns: ns.to_string(), name: name.to_string(), required_roles: roles,
        issuer: crate::knowledge::IssuerId::new(issuer).expect("issuer"), issued_at_ms,
    };
    let sig = crate::tls::sign_bytes(key, &body.canonical_bytes()).to_vec();
    signed_record(body, sig)
}
