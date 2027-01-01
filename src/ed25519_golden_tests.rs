//! **Ed25519 golden vectors for some of this crate's signing sites** (the ed25519-dalek 2 → 3 upgrade, 2026-12-06).
//! Each site signs a message it builds itself; the signature over it, from a fixed seed and fixed inputs, is pinned in
//! `tests/fixtures/ed25519/vectors.json` — written by ed25519-dalek 2.2.0 before the upgrade, read unchanged after.
//! The primitive is pinned in `mycelium-core` (`ed25519_golden_tests`); the published cross-language vectors
//! (`tests/fixtures/{cs,decision,possession}/vector.json`) pin the client signature, the grant decision and the
//! possession proof; this file pins a role
//! claim. Each record also verifies through its own reader. **Not pinned here, record by record:** the KV update
//! (`mycelium_core::framing`), `CaCommitment::sign`, the revocation records, the identity proof, the OIDC exchange, the
//! grant records. They sign through the same `sign_bytes` /
//! `Signer::sign`, which the core's vectors pin. **Not here at all:** the federation's records, AgentFacts, the contract
//! net's, the knowledge layer's, the audit log's and the rights ledger's head, signed in the envelope (`mycelium_core::sig`), whose vectors are `tests/fixtures/sig-v3/`.

use ed25519_dalek::SigningKey;
use mycelium_core::NodeId;

const FIXTURE: &str = include_str!("../tests/fixtures/ed25519/vectors.json");

fn hex(b: &[u8]) -> String {
    b.iter().map(|x| format!("{x:02x}")).collect()
}

/// As `mycelium_core`'s `check_against_fixture`, both ways: every `root.*` entry is computed here.
fn check(computed: &[(String, String)]) {
    let pinned: serde_json::Value = serde_json::from_str(FIXTURE).expect("vectors.json parses");
    let mut bad = Vec::new();
    for name in pinned.as_object().expect("vectors.json is an object").keys() {
        if name.starts_with("root.") && !computed.iter().any(|(n, _)| n == name) {
            bad.push(format!("UNCHECKED {name}: pinned, but this test computes no such entry"));
        }
    }
    for (name, got) in computed {
        match pinned.get(name).and_then(|v| v.as_str()) {
            Some(want) if want == got => {}
            Some(want) => bad.push(format!("CHANGED {name}: pinned {want}, now {got}")),
            None => bad.push(format!("MISSING \"{name}\": \"{got}\",")),
        }
    }
    assert!(bad.is_empty(), "{} Ed25519 golden vector(s) differ:\n{}", bad.len(), bad.join("\n"));
}

fn key() -> SigningKey {
    SigningKey::from_bytes(&[0x07; 32])
}

fn node() -> NodeId {
    NodeId::new("10.0.0.2", 7946).unwrap()
}

#[test]
fn every_signing_site_signs_the_pinned_bytes() {
    let sk = key();
    let mut out: Vec<(String, String)> = Vec::new();

    use crate::agent::{RoleClaim, SignedRoleClaim};
    let claim = SignedRoleClaim::sign(RoleClaim::new(node(), ["operator".into(), "auditor".into()], 2, 1_794_000_000_000), &sk);
    assert!(claim.verify(&sk.verifying_key().to_bytes()));
    out.push(("root.role_claim".into(), hex(&claim.sig)));
    check(&out);
}
