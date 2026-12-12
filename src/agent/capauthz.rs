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
//! node's own included) and the coverage-gap detector. **Only a signed policy reaches them**
//! ([`read_policy`]): `set_capability_authz` signs with this node's key and a reader verifies it
//! under the signer's trusted keys; an unsigned or unverified policy applies at `resolve` only, as
//! before, and is counted (`cap_authz_unsigned_policies`). `/mcp` tools are outside capauthz: an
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

/// The prefix of a **signed** policy record (ER35 PR B, round 2 of #971's review). A legacy record is a bare
/// [`CapAuthzPolicy`]; its fixed-int encoding starts with a little-endian `u64` length, which these bytes are not.
const SIGNED_POLICY_MAGIC: &[u8; 6] = b"MCAZS1";

/// What a signed policy's signature covers: the path it was written under, the roles, the signer and when. Binding
/// the path means a signed record copied to another `sys/capauthz/` key does not verify there.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
struct SignedPolicyBody {
    ns:             String,
    name:           String,
    required_roles: Vec<String>,
    signer:         NodeId,
    issued_at_ms:   u64,
}

#[derive(Clone, Debug, Serialize, Deserialize)]
struct SignedPolicy {
    body: SignedPolicyBody,
    sig:  Vec<u8>,
}

/// The policy record for `ns/name`, signed with this node's identity key — or, on a node with no `tls` identity,
/// the legacy unsigned record (which applies at `resolve` only; see [`read_policy`]).
pub(crate) fn policy_record(ctx: &TaskCtx, ns: &str, name: &str, roles: Vec<String>) -> bytes::Bytes {
    let Some(tls) = ctx.tls.get() else {
        return CapAuthzPolicy { required_roles: roles }.encode();
    };
    let body = SignedPolicyBody {
        ns: ns.to_string(), name: name.to_string(), required_roles: roles, signer: ctx.node_id.clone(),
        issued_at_ms: mycelium_core::sim_seam::wall_now_ms(),
    };
    let msg = mycelium_core::serde_fixint::to_vec(&body).unwrap_or_default();
    let sig = crate::tls::sign_bytes(&tls.signing_key(), &msg).to_vec();
    let mut out = SIGNED_POLICY_MAGIC.to_vec();
    out.extend(mycelium_core::serde_fixint::to_vec(&SignedPolicy { body, sig }).unwrap_or_default());
    bytes::Bytes::from(out)
}

/// Set (or, with an empty `roles`, effectively open) the authorization policy for `ns/name`. Writes
/// `sys/capauthz/{ns}/{name}`, **signed by this node** when it has a `tls` identity; gossips to every node, which
/// then enforces it — a signed policy at every resolver door, an unsigned one at `resolve` only ([`read_policy`]).
pub(crate) fn set_policy(ctx: &TaskCtx, ns: &str, name: &str, roles: Vec<String>) -> bool {
    mycelium_core::kv_handle::KvHandle::from_core(std::sync::Arc::clone(&ctx.core))
        .set(capauthz_key(ns, name), policy_record(ctx, ns, name, roles))
}

/// A `sys/capauthz/{ns}/{name}` record as a reader judges it.
#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) enum PolicyRead {
    /// No record, an undecodable one, or no roles: open.
    Open,
    /// Signed by a node under a key this reader trusts for it (`known_verifying_keys`: the same trust root role
    /// claims are verified against), for this path. Applied at every resolver door.
    Verified(Vec<String>),
    /// A legacy unsigned record, or a signed one whose signature, signer key or path does not verify. Applied at
    /// `resolve` / `resolve_for_caller` only — what an unsigned policy decided before ER35 PR B — and counted
    /// (`cap_authz_unsigned_policies`) at a caller-facing door.
    Unverified(Vec<String>),
}

/// Read and judge the policy for `ns/name` (owner-signed-records rule: a security-bearing record is verified at read;
/// a record that does not verify does not widen its reach).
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
        let msg = mycelium_core::serde_fixint::to_vec(&signed.body).unwrap_or_default();
        let verified = signed.body.ns == ns && signed.body.name == name
            && super::helpers::known_verifying_keys(ctx, &signed.body.signer)
                .iter()
                .any(|vk| crate::tls::verify_bytes(vk, &msg, &signed.sig));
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

/// A signed policy record built with an explicit key — for tests that need a signer this node trusts (or does not).
#[cfg(test)]
pub(crate) fn signed_record_for_tests(
    ns: &str, name: &str, roles: Vec<String>, signer: &NodeId, key: &ed25519_dalek::SigningKey,
) -> bytes::Bytes {
    let body = SignedPolicyBody {
        ns: ns.to_string(), name: name.to_string(), required_roles: roles, signer: signer.clone(), issued_at_ms: 1,
    };
    let msg = mycelium_core::serde_fixint::to_vec(&body).unwrap_or_default();
    let sig = crate::tls::sign_bytes(key, &msg).to_vec();
    let mut out = SIGNED_POLICY_MAGIC.to_vec();
    out.extend(mycelium_core::serde_fixint::to_vec(&SignedPolicy { body, sig }).unwrap_or_default());
    bytes::Bytes::from(out)
}
