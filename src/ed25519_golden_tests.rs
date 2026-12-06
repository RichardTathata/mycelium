//! **Ed25519 golden vectors for some of this crate's signing sites** (the ed25519-dalek 2 → 3 upgrade, 2026-12-06).
//! Each site signs a message it builds itself; the signature over it, from a fixed seed and fixed inputs, is pinned in
//! `tests/fixtures/ed25519/vectors.json` — written by ed25519-dalek 2.2.0 before the upgrade, read unchanged after.
//! The primitive is pinned in `mycelium-core` (`ed25519_golden_tests`); the published cross-language vectors
//! (`tests/fixtures/{cs,decision,possession}/vector.json`) pin the client signature, the grant decision and the
//! possession proof; this file pins a consensus payload, a member removal, a federation credential, a
//! knowledge record, a grant-use record, and, under `compliance`, an audit record, an audit checkpoint and a role
//! claim. Each record also verifies through its own reader. **Not pinned here, record by record:** the KV update
//! (`mycelium_core::framing`), `CaCommitment::sign`, the revocation records, the identity proof, the OIDC exchange, the
//! federation edge's `signed`, the grant records, the knowledge heads and the wasm host's rights head. They sign
//! through the same `sign_bytes` / `Signer::sign`, which the core's vectors pin.

use ed25519_dalek::SigningKey;
use mycelium_core::NodeId;

const FIXTURE: &str = include_str!("../tests/fixtures/ed25519/vectors.json");

fn hex(b: &[u8]) -> String {
    b.iter().map(|x| format!("{x:02x}")).collect()
}

/// As `mycelium_core`'s `check_against_fixture`, both ways: every `root.*` entry is computed here, except the ones a
/// build without their feature cannot reach (`not_in_this_build`), which are named rather than silently skipped.
fn check(computed: &[(String, String)], not_in_this_build: &[&str]) {
    let pinned: serde_json::Value = serde_json::from_str(FIXTURE).expect("vectors.json parses");
    let mut bad = Vec::new();
    for name in pinned.as_object().expect("vectors.json is an object").keys() {
        if name.starts_with("root.") && !not_in_this_build.contains(&name.as_str()) && !computed.iter().any(|(n, _)| n == name) {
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
    let vk = sk.verifying_key().to_bytes();
    let mut out: Vec<(String, String)> = Vec::new();

    // A consensus payload, as `sign_payload` signs it.
    #[cfg(feature = "consensus")]
    {
        let body = b"a consensus message body".to_vec();
        let sig = crate::tls::sign_bytes(&sk, &crate::consensus::consensus_signing_message(&body));
        assert!(crate::consensus::verify_consensus_signature(&[vk], &body, &sig));
        out.push(("root.consensus_payload".into(), hex(&sig)));
    }

    // A member removal (owner-signed under the authority's key).
    {
        let removal = crate::membership::MemberRemoval {
            authority: crate::knowledge::IssuerId::new("authority/fleet").unwrap(),
            node: node(),
            keys: vec![[9u8; 32]],
            seq: 3,
            issued_at_ms: 1_794_000_000_123,
            reason: "compromised".into(),
        };
        let sig = crate::tls::sign_bytes(&sk, &removal.canonical_bytes());
        assert!(crate::tls::verify_bytes(&vk, &removal.canonical_bytes(), &sig));
        out.push(("root.member_removal".into(), hex(&sig)));
    }

    // A federation credential, as the origin domain presents it.
    {
        let caller = crate::federation::call::FederatedCaller {
            origin_domain: crate::federation::DomainId::new("alpha").unwrap(),
            principal: "token:fleet/forecaster".into(),
            export: "weather.forecast".into(),
            issued_at_ms: 1_794_000_000_000,
            expires_at_ms: 1_794_000_060_000,
            body_sha256: Some([5u8; 32]),
        };
        let presented = crate::federation::edge::PresentedCall::sign(&caller, &sk);
        out.push(("root.federation_presented_call".into(), presented.signature.clone()));
    }

    // A knowledge record.
    {
        let record = crate::knowledge::KnowledgeRecord::new(
            crate::knowledge::IssuerId::for_node(&node()),
            crate::knowledge::RecordKind::Assessment,
            1_000,
            "release/x",
            b"j".to_vec(),
            vec![],
        )
        .unwrap();
        out.push(("root.knowledge_record".into(), hex(&crate::tls::sign_bytes(&sk, &record.canonical_bytes()))));
    }

    // A grant-use record.
    {
        let mut r = crate::agent::grant_use::UseRecord {
            v: 1,
            kind: crate::agent::grant_use::UseKind::Use,
            grant: "01a1bda0b40f0000-10.0.0.2:7946".into(),
            door: "gateway".into(),
            node: node().to_string(),
            use_id: "u-1".into(),
            at_ms: 1_794_000_000_456,
            until_ms: 0,
            signer: String::new(),
            sig: String::new(),
        };
        r.sign_with(&sk);
        out.push(("root.grant_use_record".into(), format!("{}|{}", r.signer, r.sig)));
    }

    #[cfg(feature = "compliance")]
    {
        use crate::agent::{AuditAction, AuditCheckpoint, AuditOutcome, AuditRecord, RoleClaim, SignedAuditCheckpoint, SignedAuditRecord, SignedRoleClaim};
        let rec = AuditRecord {
            node_id: node(),
            seq: 7,
            hlc: 0x0001_0203_0405_0607,
            principal: "token:fleet/auditor".into(),
            action: AuditAction::Write,
            target: "kv/a".into(),
            outcome: AuditOutcome::Success,
            detail: Some("d".into()),
            prev_hash: [3u8; 32],
        };
        let s = SignedAuditRecord::sign(rec, &sk);
        assert!(s.verify(&vk));
        out.push(("root.audit_record".into(), hex(&s.sig)));
        let cp = SignedAuditCheckpoint::sign(AuditCheckpoint { node_id: node(), checkpoint_seq: 2, prev_hash: [4u8; 32], hlc: 99 }, &sk);
        assert!(cp.verify_any(&[vk]));
        out.push(("root.audit_checkpoint".into(), hex(&cp.sig)));
        let claim = SignedRoleClaim::sign(RoleClaim::new(node(), ["operator".into(), "auditor".into()], 2, 1_794_000_000_000), &sk);
        assert!(claim.verify(&vk));
        out.push(("root.role_claim".into(), hex(&claim.sig)));
    }

    #[allow(unused_mut)]
    let mut not_in_this_build: Vec<&str> = Vec::new();
    #[cfg(not(feature = "consensus"))]
    not_in_this_build.push("root.consensus_payload");
    #[cfg(not(feature = "compliance"))]
    not_in_this_build.extend(["root.audit_record", "root.audit_checkpoint", "root.role_claim"]);
    check(&out, &not_in_this_build);
}
