//! **A digest this crate writes, signs or sends stays byte for byte what it is**, whatever version of `sha2` computes it. A new value here is a
//! change of a stored, signed or published format, never a detail of an update. An electorate's carry set is pinned beside its code
//! (`migration.rs`). Not pinned: the id of a grant's use, which holds a clock, and the configuration's digest, which changes with every new field.
//!
//! The values were taken with `sha2` 0.10.9. The plain vectors are Python's `hashlib`, so they stand on no library of ours. Digests that are
//! a plain SHA-256 of bytes the caller holds (the journal's hashes, a value's, a consent key's id) rest on those vectors.

use crate::agent::{action_evaluator, audit, call_journal, causal, client_sig, declared_authority, electorate, exchanged_token, exposure, fleet_history, gateway_authority, split_decision, tasks, transparency};
use crate::mandate::{Mandate, PrincipalId, TermId};
use crate::node_id::NodeId;
use bytes::Bytes;
use sha2::{Digest, Sha256};

fn hex(b: impl AsRef<[u8]>) -> String {
    b.as_ref().iter().map(|b| format!("{b:02x}")).collect()
}

/// The bytes `0, 1, 2, …` modulo 251, which no block size divides.
fn bytes(n: usize) -> Vec<u8> {
    (0..n).map(|i| (i % 251) as u8).collect()
}

/// Every length from none to five blocks, and 64 KiB, in one piece and in pieces of every size from 1 to 130.
#[test]
fn sha256_is_what_another_library_computes_in_one_piece_and_in_many() {
    let (mut all, data) = (Sha256::new(), bytes(65_536));
    for n in 0..=320 {
        all.update(Sha256::digest(&data[..n]));
    }
    assert_eq!(hex(all.finalize()), "372cafb34ed1c019aa4a6b34126992760b927c973f51349d3c903a4b10d81193", "every length to 320");
    assert_eq!(hex(Sha256::digest(&data)), "4b640d85ab3ba30fd02c9fc9db4a8928f416322ad27022ea58a65aaee68a4df2", "64 KiB");
    for piece in 1..=130 {
        let mut h = Sha256::new();
        data[..4_099].chunks(piece).for_each(|c| h.update(c));
        assert_eq!(h.finalize(), Sha256::digest(&data[..4_099]), "in pieces of {piece}");
    }
}

#[test]
fn every_digest_with_a_layout_of_its_own_is_pinned() {
    let node = |port| NodeId::new("127.0.0.1", port).unwrap();
    let json = serde_json::json!({ "b": [1, 2.5, null], "a": "Café" });
    let record = audit::AuditRecord {
        node_id: node(7001), seq: 7, hlc: 99, principal: "token:a".into(), action: audit::AuditAction::Invoke, target: "t/1".into(),
        outcome: audit::AuditOutcome::Denied, detail: Some("why".into()), prev_hash: [3; 32],
    };
    let call = call_journal::CallHandle { door: "mcp", principal: "token:a".into(), names: ["s".into(), "1".into()] };
    let mut decl = electorate::ElectorateDecl { group: "g".into(), epoch: 2, members: vec![node(7001), node(7002)], exclusive_default: true, ..Default::default() };
    decl.supersedes = Some(electorate::Superseded { epoch: 1, digest: [1; 32], envelope: [2; 32], members: vec![node(7001)] });
    decl.predecessors = ["old".to_string()].into();
    let life = crate::consensus_life::Envelope::new("lock/x", Bytes::from_static(b"v"), crate::consensus_life::Term::Permanent, 5, node(7001), 9);
    let mandate = Mandate {
        holder: PrincipalId::new("node:a").unwrap(), established_by: PrincipalId::new("operator:b").unwrap(), purpose: "p".into(), scope: "s".into(),
        operations: vec!["op".into(), "op2".into()], epoch: 3, term: TermId::new("t1").unwrap(), valid_from_ms: 1, valid_until_ms: 2,
    };
    let issuer = crate::knowledge::IssuerId::new("lab").unwrap();
    let knowledge = crate::knowledge::KnowledgeRecord::new(issuer.clone(), crate::knowledge::RecordKind::Claim, 5, "subject", b"body".to_vec(), vec![]).unwrap();
    let head = crate::knowledge::store::Head { issuer, stream: "s".into(), record: knowledge.id().clone(), seq: 4, prev: Some([7; 32]) };
    let op = crate::OperationId::new("op-1");
    let external = crate::effects::external::ExternalEffect {
        effect: crate::effects::Effect::new(op.clone(), crate::AttemptId::of(&op, 1), b"pay".to_vec()),
        class: crate::effects::external::EffectClass::Compensatable { compensation: "refund".into() },
        probe_budget: crate::effects::external::ProbeBudget { max_probes: 3, max_age_ms: 60_000 }, composition: None,
    };
    let leaves = [transparency::leaf_hash(b"a"), transparency::leaf_hash(b"b"), transparency::leaf_hash(b"c")];
    let consent = crate::dev_consent::Store::at(std::env::temp_dir(), "fleet", "dev").unwrap().key_path();
    let (b, m) = (node(7001), node(7002));
    // The signature of the vector `mandate__grant.json`: the tag is a digest of its text.
    let signature = mycelium_core::sig::Signature::from_base64("AbtB8BS+AlQhtLksB+LMX4hpp1deYyUgsvizUVLzGtfYtdIchFlW03tZk6tajeVDh3ie65Ot522dTTC0kwsBItjFeMSmyT3nAQ==").unwrap();
    let tag = gateway_authority::CallTag::of(&crate::mandate::grant::SignedMandateGrant { mandate: mandate.clone(), signature });
    let got = [
        ("arguments_digest", hex(client_sig::client_arguments_digest(&json)), "d5ad7acc1f022c22e833884ccac6eb7c40d1e1f5adc9a8335b3fa8c414a8c101"),
        ("arguments_digest, its canonical bytes", hex(action_evaluator::arguments_digest(br#"{"text":"dispatch"}"#)), "719121f66b67e12629032511ad5cff8f9b541591eed0fffbe645b9f5e14a7a23"),
        ("a rule's counter", action_evaluator::Rule::new("a", "b", "c").counter_key(), "ea7fb08b7a2dc4619ffb7c7bb38d95a2"),
        ("an audit record", hex(record.content_hash()), "e1911d30aa3092d50a8ab5f0777f8e13717ef416d33721e9e71c10aa93fefe1e"),
        ("the audit's Merkle root", hex(transparency::merkle_root(&leaves)), "e9636069c740c9ff51625b01a0b040396d265a9b920cc6febdfa5ecc9f58ecce"),
        ("a causal content hash", causal::content_hash(b"abc"), "ba7816bf8f01cfea414140de5dae2223b00361a396177a9cb410ff61f20015ad"),
        ("a call in the gateway's journal", hex(call.digest(b"salt")), "f78400597a3dbc05a6481434bd059aaf6ff296a9977205f75c1f0e33b24a9afc"),
        ("a declared policy's revision", declared_authority::revision(b"rules"), "declared:6c621d1a05138a78"),
        ("an electorate", hex(decl.digest()), "1551e11426347409cfde1e4f9d456eb939aeb9826b3ca2e9fc88aae645658872"),
        ("a decision's identity", hex(life.identity()), "e429d533d5cc475f6a6168a27581640dae9403d4530c977295df6cc00900bfe9"),
        ("a proposal's value", hex(crate::consensus::value_digest(&Bytes::from_static(b"v"))), "4c94485e0c21ae6c41ce1dfe7b6bfaceea5ab68e40a2476f50208e526f506080"),
        ("a key's JWK thumbprint", exchanged_token::ed25519_jwk_thumbprint(&[5; 32]), "B73lVMuei8CWqXPiQXaJTUS8HuMada9jrxM6Z5JSVbA"),
        ("an exposure's name", exposure::digest("x"), "2d711642b726b04401627ca9fbac32f5"),
        ("a fleet counter's name", fleet_history::digest16("x"), "2d711642b726b04401627ca9fbac32f5"),
        ("a split decision's key", hex(split_decision::digest16("x")), "2d711642b726b04401627ca9fbac32f5"),
        ("a bootstrap keeper's rank", tasks::bootstrap_keeper_rank(&b, &m).0.to_string(), "9309806258204862102"),
        ("a prepared effect", crate::effects::external::prepared_record_hash(&external, "scope"), "5496c95b8315191f6b069a29d375f14bbe792b0d2b39147fd7522b23cf466f34"),
        ("a federated call's body", hex(crate::federation::call::FederatedCaller::digest_of(b"abc")), "ba7816bf8f01cfea414140de5dae2223b00361a396177a9cb410ff61f20015ad"),
        ("a partner's key", hex(crate::federation::pinning::ed25519_spki_sha256(&[5; 32])), "0aefd740d004035044a3d94470e82fcdf100b8417fe2457dcb0b071b10191d90"),
        ("an item's fingerprint", hex(crate::item_ledger::Fingerprint::of(&[b"stage", b"key", b"payload"]).0), "735da747f672a375b7c46245fbac790e"),
        ("a knowledge record's id", hex(knowledge.id().digest), "485236a1a9914637b71b557c3a3bc156bd553e4355b05138a5893d81978b4c09"),
        ("a knowledge head", hex(head.digest()), "7865b88e1d5123b3c4b24ede2617222f618b6ad8311bf20fba7c4c227ff6a807"),
        ("a call's revocation key", tag.to_hex(), "1f111226a981af24d24fcc789f5b4f1f"),
        ("a mandate", hex(mandate.digest()), "ae67628789b62e552e57e125452c6943378a8d4570b98850da320ed51a277002"),
        ("a consent key's file", consent.file_name().unwrap().to_string_lossy().into_owned(), "consent+fleet+dev+a9fbc5206dc6731b.v3.key.p8"),
    ];
    let wrong: Vec<String> = got.iter().filter(|(_, is, was)| is != was).map(|(what, is, was)| format!("{what}: {is}, was {was}")).collect();
    assert!(wrong.is_empty(), "{}", wrong.join("\n"));
}
