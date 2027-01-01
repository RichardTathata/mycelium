//! An evidence file: what it shows, what it does not let anybody change, and what it says it cannot show.

use super::*;
use crate::WITNESS_TARGET;
use crate::agent::audit::{AuditAction, AuditOutcome, AuditRecord};
use crate::agent::audit_history::tests::{at, fresh, node, T};
use mycelium_core::tls::key_file::PairKey;
use std::path::Path;

/// A key of `n` and its certificate record, made by the CA in `ca`.
struct Certified {
    key: PairKey,
    record: Vec<u8>,
}

fn certified(ca: &Path, n: &NodeId, tag: &str) -> Certified {
    let (cert, key) = mycelium_core::tls::issue_node_cert(ca, n, &ca.join(tag)).unwrap();
    Certified { key: PairKey::parse(&std::fs::read(key).unwrap()).unwrap(), record: mycelium_core::tls::node_record::from_pem(&std::fs::read_to_string(cert).unwrap()).unwrap() }
}

fn ca_der(ca: &Path) -> Vec<u8> {
    mycelium_core::tls::certificates_in_pem(&std::fs::read_to_string(ca.join("ca-cert.pem")).unwrap()).unwrap().remove(0)
}

fn fleet_of(ca: &Path) -> mycelium_core::sig::FleetId {
    mycelium_core::tls::fleet_profile(&ca_der(ca)).unwrap().fleet
}

fn record(n: &NodeId, seq: u64, ms: u64, prev: [u8; 32], target: &str, detail: Option<String>) -> AuditRecord {
    AuditRecord { node_id: n.clone(), seq, hlc: at(ms), principal: "mycelium".into(), action: AuditAction::Admin, target: target.into(), outcome: AuditOutcome::Success, detail, prev_hash: prev }
}

/// Records of `n`, each by its key at its time.
fn stream(fleet: mycelium_core::sig::FleetId, n: &NodeId, by: &[(&Certified, u64)]) -> Vec<SignedAuditRecord> {
    let mut prev = [0; 32];
    by.iter().enumerate().map(|(i, (k, ms))| {
        let r = record(n, i as u64, *ms, prev, &format!("t/{i}"), None);
        prev = r.content_hash();
        SignedAuditRecord::sign(r, fleet, k.key.ed25519()).unwrap()
    }).collect()
}

/// A note of `witness` that it saw `r` at `ms`.
fn noted(fleet: mycelium_core::sig::FleetId, witness: &NodeId, k: &Certified, r: &SignedAuditRecord, ms: u64) -> SignedAuditRecord {
    let hash: String = r.record.content_hash().iter().map(|b| format!("{b:02x}")).collect();
    let detail = format!("{{\"saw\":[{{\"node\":\"{}\",\"seq\":{},\"content_hash\":\"{hash}\",\"at_ms\":{ms}}}]}}", r.record.node_id, r.record.seq);
    SignedAuditRecord::sign(record(witness, 40, ms, [5; 32], WITNESS_TARGET, Some(detail)), fleet, k.key.ed25519()).unwrap()
}

fn file(n: &NodeId, parts: Vec<Part>) -> String {
    let mut lines = vec![serde_json::to_string(&Header { schema: EVIDENCE_SCHEMA.into(), node: n.to_string(), made_by: "10.0.0.9:1".into(), made_at_ms: 1 }).unwrap()];
    let end = Part::End { parts: parts.len() };
    lines.extend(parts.iter().chain([&end]).map(|p| serde_json::to_string(p).unwrap()));
    lines.join("\n") + "\n"
}

fn records_of(r: &[SignedAuditRecord]) -> Vec<Part> {
    r.iter().map(|r| Part::Record(B64.encode(r.encode()))).collect()
}

fn cert(c: &Certified) -> Part {
    Part::Certificate(B64.encode(&c.record))
}

fn standing(r: &EvidenceReport) -> Vec<(&str, u64)> {
    r.standing.iter().map(|(k, n)| (k.as_str(), *n)).collect()
}

fn ca_dir(tag: &str) -> std::path::PathBuf {
    let (dir, _) = fresh(tag);
    mycelium_core::tls::mint_ca(&dir).unwrap();
    dir
}

/// **After a theft.** What a witness saw five minutes before it stands on the witness's word, though the reader has the file alone; the last stretch
/// is the node's own word. The report names each signer's CA, who saw what, and from which seq nobody did.
#[test]
fn a_file_shows_who_saw_what_before_a_theft_and_says_from_where_on_nobody_did() {
    let ca = ca_dir("ev-theft");
    let (fleet, n, w) = (fleet_of(&ca), node(), NodeId::new("127.0.0.1", 7101).unwrap());
    let (old, wk) = (certified(&ca, &n, "old"), certified(&ca, &w, "w"));
    std::thread::sleep(std::time::Duration::from_millis(5)); // two first issues in one millisecond have no order
    let new = certified(&ca, &n, "new");
    let since = mycelium_core::sim_seam::wall_now_ms() - 60_000;
    let r = stream(fleet, &n, &[(&old, since - 9_000_000), (&old, since - 8_000_000), (&old, since - 1_000), (&new, since + 9_000)]);
    let pem = mycelium_core::tls::node_record::to_pem(&old.record).unwrap();
    let theft = mycelium_core::tls::revoke_node_key(&ca, &n, mycelium_core::tls::RevokedKey::Certificate(&pem), mycelium_core::removal::RevocationKind::Stolen, since, None).unwrap();
    let mut parts = vec![cert(&old), cert(&new), cert(&wk), Part::CaRevocation(B64.encode(theft.encode())), Part::Note(B64.encode(noted(fleet, &w, &wk, &r[1], since - 7_000_000).encode()))];
    parts.extend(records_of(&r));
    let report = verify_evidence(&file(&n, parts), &[ca_der(&ca)]).unwrap();
    let text = report.text();
    let _ = std::fs::remove_dir_all(&ca);
    assert_eq!(standing(&report), [("attested:current_key", 1), ("attested:own_word", 1), ("attested:witnessed", 2)]);
    assert!(report.holds() && report.breaks.is_empty());
    assert_eq!((report.noted_up_to, report.notes.len(), report.notes[0].witness.as_str()), (Some(1), 1, "127.0.0.1:7101"));
    let states: Vec<(&str, &str)> = report.signers.iter().map(|s| (s.node.as_str(), s.state)).collect();
    assert_eq!(states, [("127.0.0.1:7100", "newest"), ("127.0.0.1:7100", "stolen"), ("127.0.0.1:7101", "newest")]);
    assert!(report.signers.iter().all(|s| s.ca.contains("generation 0")), "{:?}", report.signers);
    for says in ["ONLY THE NODE'S OWN", "from seq 2 on", "That it is complete", "word of 1 other node", "That the time given for the theft is right", "if the CA's own key was stolen"] {
        assert!(text.contains(says), "the report does not say `{says}`:\n{text}");
    }
    assert!(text.contains("1 other node(s) of the fleet say(s) so, and nobody else: 127.0.0.1:7101"), "{text}");
}

/// **What the file says of itself.** A checkpoint of the node that names a later record; a note that counts for nothing, and why; the earlier notes of a witness whose later one the node
/// explained; a newer key whose certificate was left out. And how `verify` ends, for a script.
#[test]
fn a_file_tells_what_is_missing_and_which_notes_do_not_count() {
    use crate::agent::revocation_record::Ending;
    let ca = ca_dir("ev-says");
    let (fleet, n, w) = (fleet_of(&ca), node(), NodeId::new("127.0.0.1", 7101).unwrap());
    let apart = || std::thread::sleep(std::time::Duration::from_millis(5));
    let (k, w_old) = (certified(&ca, &n, "n"), certified(&ca, &w, "w-old"));
    apart();
    let (newer, w_new) = (certified(&ca, &n, "n2"), certified(&ca, &w, "w-new"));
    let cas = [ca_der(&ca)];
    let of = |extra: Vec<Part>, r: &[SignedAuditRecord]| verify_evidence(&file(&n, [vec![cert(&k), cert(&w_old), cert(&w_new)], extra, records_of(r)].concat()), &cas).unwrap();
    let r = stream(fleet, &n, &[(&k, T), (&k, T + 1), (&k, T + 2), (&k, T + 3)]);
    let note = |by: &Certified, of: &SignedAuditRecord, ms| Part::Note(B64.encode(noted(fleet, &w, by, of, ms).encode()));
    let (_, last) = (3, r[3].record.content_hash());
    let point = crate::agent::audit::AuditCheckpoint { node_id: n.clone(), checkpoint_seq: 4, prev_hash: last, hlc: at(T + 4), revocation_root: [0; 32], revocations: 0 };
    let point = || Part::Checkpoint(B64.encode(SignedAuditCheckpoint::sign(point.clone(), fleet, k.key.secret()).unwrap().encode()));
    let (whole, cut) = (of(vec![point()], &r), of(vec![point()], &r[..2]));
    let uncounted = of(vec![note(&w_old, &r[1], T + 9), note(&w_new, &r[0], T + 9), note(&k, &r[2], T + 9)], &r[1..]);
    // The history that was lost at a restart, which the witness had noted twice.
    let lost = stream(fleet, &n, &[(&k, T - 9), (&k, T - 8), (&k, T - 7)]);
    let hex: String = lost[2].record.content_hash().iter().map(|b| format!("{b:02x}")).collect();
    let said = format!("{{\"branches\":[{{\"seq\":2,\"content_hash\":\"{hex}\"}}],\"reason\":\"a restart\"}}");
    let word = SignedAuditRecord::sign(record(&n, 4, T + 20, last, super::super::audit_start::BRANCH_TARGET, Some(said)), fleet, k.key.ed25519()).unwrap();
    let told = [r.clone(), vec![word]].concat();
    let both = of(vec![note(&w_new, &lost[1], T - 5), note(&w_new, &lost[2], T - 4)], &told);
    let later = of(vec![note(&w_new, &lost[2], T - 4), note(&w_new, &lost[1], T - 3)], &told);
    // The node called its key stolen with a newer one, whose certificate is not among the file's.
    let ending = Ending { node: &n, kind: mycelium_core::removal::RevocationKind::Stolen, cut_off: at(T + 9), stamp: at(T + 10), reason: None, revoker_record: newer.record.clone(), revoked_record: k.record.clone() };
    let left_out = of(vec![Part::Revocation(B64.encode(SignedRevocation::sign(fleet, newer.key.secret(), ending).unwrap().encode()))], &r);
    let schema = file(&n, vec![]).replacen("mycelium.audit-evidence/1", "x\\u001b]0;y", 1);
    let strange = verify_evidence(&schema, &cas).unwrap_err();
    let _ = std::fs::remove_dir_all(&ca);
    let code = crate::audit_cli::exit_code;
    assert_eq!((code(&whole), whole.missing_up_to), (0, None));
    assert_eq!((code(&cut), cut.missing_up_to), (1, Some(3)));
    assert!(cut.text().contains("RECORDS ARE MISSING AT THE END") && cut.text().contains("went on to seq 3"), "{}", cut.text());
    assert_eq!(uncounted.notes_not_counted.values().sum::<u64>(), 3);
    for why in ["not its newest in this file", "from before the file begins", "no key that the CA certified"] {
        assert!(uncounted.text().contains(why), "{why}: {}", uncounted.text());
    }
    assert_eq!((code(&both), both.notes.iter().map(|n| n.explained).collect::<Vec<_>>()), (3, vec![true, true]));
    assert_eq!(code(&later), 1, "what the witness saw after the point that was explained is not covered");
    assert!(left_out.newer_keys_left_out == [n.to_string()] && left_out.text().contains("that key's certificate was left out"));
    assert!(whole.newer_keys_left_out.is_empty() && !strange.contains('\u{1b}'), "{strange:?}");
}

/// **A file whose end was cut off does not hold where a note in it speaks of what was cut**, and says which record is missing. Without such a note nothing in the file shows
/// it, and the report says that. A note on what was pruned away below the file's beginning is no lack.
#[test]
fn a_note_on_a_record_that_was_cut_off_is_shown() {
    let ca = ca_dir("ev-cut");
    let (fleet, n, w) = (fleet_of(&ca), node(), NodeId::new("127.0.0.1", 7101).unwrap());
    let (k, wk) = (certified(&ca, &n, "n"), certified(&ca, &w, "w"));
    let r = stream(fleet, &n, &[(&k, T), (&k, T + 1), (&k, T + 2)]);
    let with = |records: &[SignedAuditRecord], of: Option<&SignedAuditRecord>| {
        let mut parts = vec![cert(&k), cert(&wk)];
        parts.extend(of.map(|of| Part::Note(B64.encode(noted(fleet, &w, &wk, of, T + 9).encode()))));
        parts.extend(records_of(records));
        verify_evidence(&file(&n, parts), &[ca_der(&ca)]).unwrap()
    };
    let (whole, cut, unnoted, later) = (with(&r, Some(&r[2])), with(&r[..2], Some(&r[2])), with(&r[..2], None), with(&r[1..], Some(&r[0])));
    let _ = std::fs::remove_dir_all(&ca);
    assert!(whole.holds() && whole.notes[0].agrees);
    assert!(!cut.holds() && cut.notes[0].missing && cut.text().contains("THAT RECORD IS NOT IN THIS FILE"), "{}", cut.text());
    assert!(unnoted.holds() && unnoted.text().contains("That it is complete"));
    assert!(later.notes.is_empty());
}

/// **An explained branch is said, and is no plain yes.** A witness noted the history a node lost at a restart. The file holds only once the node has explained it, by the
/// very point the witness names, and the report says so then.
#[test]
fn a_file_with_an_explained_branch_says_so() {
    let ca = ca_dir("ev-branch");
    let (fleet, n, w) = (fleet_of(&ca), node(), NodeId::new("127.0.0.1", 7101).unwrap());
    let (k, wk) = (certified(&ca, &n, "n"), certified(&ca, &w, "w"));
    let lost = stream(fleet, &n, &[(&k, T), (&k, T + 1)]);
    let r = stream(fleet, &n, &[(&k, T + 50), (&k, T + 51), (&k, T + 52)]);
    let hex = |h: [u8; 32]| h.iter().map(|b| format!("{b:02x}")).collect::<String>();
    let with = |of: Option<&SignedAuditRecord>| {
        let mut all = r.clone();
        all.extend(of.map(|p| {
            let said = format!("{{\"branches\":[{{\"seq\":{},\"content_hash\":\"{}\"}}],\"reason\":\"restarted\\nwithout [persistence]\"}}", p.record.seq, hex(p.record.content_hash()));
            SignedAuditRecord::sign(record(&n, 3, T + 60, r[2].record.content_hash(), super::super::audit_start::BRANCH_TARGET, Some(said)), fleet, k.key.ed25519()).unwrap()
        }));
        let mut parts = vec![cert(&k), cert(&wk), Part::Note(B64.encode(noted(fleet, &w, &wk, &lost[1], T + 9).encode()))];
        parts.extend(records_of(&all));
        verify_evidence(&file(&n, parts), &[ca_der(&ca)]).unwrap()
    };
    let (silent, other, told) = (with(None), with(Some(&lost[0])), with(Some(&lost[1])));
    let _ = std::fs::remove_dir_all(&ca);
    assert_eq!((silent.holds(), silent.explained_branches.len()), (false, 0));
    assert_eq!((other.holds(), other.explained_branches.len()), (false, 1), "it explained another point");
    assert!(told.holds() && !told.notes[0].agrees && told.notes[0].explained);
    let text = told.text();
    assert!(text.contains("EXPLAINED BRANCH AT SEQ 1") && text.contains("restarted without [persistence]") && text.contains("of the explained branch"), "{text}");
}

/// **Two CAs.** Records under the earlier one are checked with its certificate, and each signer is shown under its own; without it they are neither forged
/// nor good, and the report asks for it.
#[test]
fn a_history_across_two_cas_names_the_ca_of_each_signer() {
    let (one, two) = (ca_dir("ev-ca-1"), fresh("ev-ca-2").0);
    let _ = std::fs::remove_dir_all(&two);
    mycelium_core::tls::commit_successor(&one, &two).unwrap();
    let (fleet, n) = (fleet_of(&one), node());
    let first = certified(&one, &n, "n");
    std::thread::sleep(std::time::Duration::from_millis(5));
    let second = certified(&two, &n, "n");
    let r = stream(fleet, &n, &[(&first, T), (&first, T + 1), (&second, T + 2)]);
    let text = file(&n, [vec![cert(&first), cert(&second)], records_of(&r)].concat());
    let both = verify_evidence(&text, &[ca_der(&two), ca_der(&one)]).unwrap();
    let new_only = verify_evidence(&text, &[ca_der(&two)]).unwrap();
    let stranger = ca_dir("ev-ca-3");
    let mixed = verify_evidence(&text, &[ca_der(&two), ca_der(&stranger)]);
    let strange = verify_evidence(&text, &[ca_der(&stranger)]).unwrap();
    for d in [one, two, stranger] {
        let _ = std::fs::remove_dir_all(d);
    }
    assert_eq!(standing(&both), [("attested:current_key", 1), ("attested:linked_by_current_key", 2)]);
    assert!(both.signers[0].ca.contains("generation 1") && both.signers[1].ca.contains("generation 0"), "{:?}", both.signers);
    assert_eq!((standing(&new_only), new_only.unknown_certificates, new_only.holds()), (vec![("attested:current_key", 1), ("unattested:signer_unknown", 2)], 1, false));
    assert!(new_only.text().contains("pass the fleet's earlier one too"));
    assert!(mixed.is_err_and(|e| e.contains("not all of one fleet")));
    assert!(!strange.holds() && strange.signers.is_empty(), "under a stranger's CA nothing stands");
}

/// Whoever carries the file can change nothing in it unseen: not a record, a certificate, a note or the end; nor put one in or take one out of the middle.
#[test]
fn a_file_that_was_touched_does_not_hold() {
    let ca = ca_dir("ev-touch");
    let (fleet, n, w) = (fleet_of(&ca), node(), NodeId::new("127.0.0.1", 7101).unwrap());
    let (k, wk, foreign) = (certified(&ca, &n, "n"), certified(&ca, &w, "w"), certified(&ca, &NodeId::new("127.0.0.1", 7102).unwrap(), "x"));
    let r = stream(fleet, &n, &[(&k, T), (&k, T + 1), (&k, T + 2)]);
    let note = |k: &Certified| Part::Note(B64.encode(noted(fleet, &w, k, &r[1], T + 9).encode()));
    let cas = [ca_der(&ca)];
    let of = |parts: Vec<Part>| verify_evidence(&file(&n, parts), &cas);
    let good = of([vec![cert(&k), cert(&wk), note(&wk)], records_of(&r)].concat()).unwrap();
    let whole = file(&n, [vec![cert(&k), cert(&wk), note(&wk)], records_of(&r)].concat());
    // Every byte of the first record, and one of each other part.
    let mut slipped = Vec::new();
    let bytes = r[0].encode();
    for i in 0..bytes.len() {
        let mut b = bytes.to_vec();
        b[i] ^= 1;
        let mut parts = [vec![cert(&k)], records_of(&r)].concat();
        parts[1] = Part::Record(B64.encode(b));
        if of(parts).is_ok_and(|r| r.holds()) {
            slipped.push(i);
        }
    }
    let other = SignedAuditRecord::sign(record(&n, 1, T + 1, r[0].record.content_hash(), "swapped", None), fleet, foreign.key.ed25519()).unwrap();
    let without = |i: usize| { let mut left = r.clone(); left.remove(i); of([vec![cert(&k)], records_of(&left)].concat()).unwrap() };
    let swapped = of([vec![cert(&k), cert(&foreign)], records_of(&[r[0].clone(), other, r[2].clone()])].concat()).unwrap();
    let cut = verify_evidence(&whole[..whole[..whole.len() - 1].rfind('\n').unwrap() + 1], &cas);
    let missing_line = verify_evidence(&whole.lines().enumerate().filter(|(i, _)| *i != 5).map(|(_, l)| format!("{l}\n")).collect::<String>(), &cas);
    // A note by a key that is not the witness's says nothing.
    let forged_note = of([vec![cert(&k), cert(&wk), note(&foreign)], records_of(&r)].concat()).unwrap();
    let twice = of([vec![cert(&k)], records_of(&[r[0].clone(), r[0].clone()])].concat());
    let (no_cert, empty) = (of(records_of(&r)).unwrap(), of(vec![]).unwrap());
    let _ = std::fs::remove_dir_all(&ca);
    assert!(good.holds() && good.noted_up_to == Some(1));
    assert_eq!(slipped, Vec::<usize>::new(), "a byte of a record could be changed");
    assert_eq!((without(1).breaks, without(0).breaks, without(1).holds()), (vec![2], vec![1], false));
    assert!(without(2).holds() && without(2).last_seq == Some(1), "the end can be left out, which is why the report says so");
    assert!(!swapped.holds() && swapped.standing.contains_key("unattested:not_signed"));
    assert!(cut.is_err_and(|e| e.contains("cut short")) && missing_line.is_err_and(|e| e.contains("parts")));
    assert!(forged_note.notes.is_empty() && twice.is_err() && !no_cert.holds() && !empty.holds());
}

/// **Whose word counts in a file.** A node's later key can call its earlier one stolen, and a thief's earlier one cannot do it to the later. A revocation in the
/// CA's name that the CA did not sign says nothing. A witness speaks with the newest key of its in the file, and signs for nobody but itself.
#[test]
fn nobody_speaks_for_another_in_a_file() {
    use crate::agent::revocation_record::Ending;
    use mycelium_core::removal::RevocationKind::Stolen;
    let (ca, other_ca) = (ca_dir("ev-word"), ca_dir("ev-word-2"));
    let (fleet, n, w) = (fleet_of(&ca), node(), NodeId::new("127.0.0.1", 7101).unwrap());
    let apart = || std::thread::sleep(std::time::Duration::from_millis(5));
    let (old, w_old) = (certified(&ca, &n, "old"), certified(&ca, &w, "w-old"));
    apart();
    let (new, w_new) = (certified(&ca, &n, "new"), certified(&ca, &w, "w-new"));
    let since = mycelium_core::sim_seam::wall_now_ms() - 60_000;
    let r = stream(fleet, &n, &[(&old, since - 9_000_000), (&new, since + 1)]);
    let cas = [ca_der(&ca)];
    let of = |extra: Vec<Part>, r: &[SignedAuditRecord]| standing_owned(&verify_evidence(&file(&n, [vec![cert(&old), cert(&new), cert(&w_old), cert(&w_new)], extra, records_of(r)].concat()), &cas).unwrap());
    let ending = |by: &Certified, of: &Certified| {
        let e = Ending { node: &n, kind: Stolen, cut_off: at(since), stamp: at(since + 9), reason: None, revoker_record: by.record.clone(), revoked_record: of.record.clone() };
        Part::Revocation(B64.encode(SignedRevocation::sign(fleet, by.key.secret(), e).unwrap().encode()))
    };
    let seen = |k: &Certified| Part::Note(B64.encode(noted(fleet, &w, k, &r[0], since - 8_000_000).encode()));
    let plain = of(vec![], &r);
    let by_the_later = of(vec![ending(&new, &old)], &r);
    let by_the_earlier = of(vec![ending(&old, &new)], &r);
    // Changed after it was signed: another time of the theft.
    let Part::Revocation(signed) = ending(&new, &old) else { unreachable!() };
    let mut changed = SignedRevocation::decode(&B64.decode(signed).unwrap()).unwrap();
    changed.revocation.cut_off = at(since - 1);
    let altered = of(vec![Part::Revocation(B64.encode(changed.encode()))], &r);
    let with_note = of(vec![ending(&new, &old), seen(&w_new)], &r);
    let with_an_old_note = of(vec![ending(&new, &old), seen(&w_old)], &r);
    // Signed by another CA, for this node's key.
    let theirs = certified(&other_ca, &n, "n");
    let pem = mycelium_core::tls::node_record::to_pem(&theirs.record).unwrap();
    let foreign = mycelium_core::tls::revoke_node_key(&other_ca, &n, mycelium_core::tls::RevokedKey::Certificate(&pem), Stolen, since, None).unwrap();
    let foreign = SignedCaRevocation { revocation: mycelium_core::tls::ca_revocation::CaRevocation { revoked_key: new.key.ed25519().verifying_key().to_bytes(), ..foreign.revocation }, ..foreign };
    let by_no_ca = of(vec![Part::CaRevocation(B64.encode(foreign.encode()))], &r);
    // The witness signs a record of the node's.
    let next = SignedAuditRecord::sign(record(&n, 2, since + 2, r[1].record.content_hash(), "x", None), fleet, w_new.key.ed25519()).unwrap();
    let by_the_witness = of(vec![seen(&w_new)], &[r.clone(), vec![next]].concat());
    for d in [ca, other_ca] {
        let _ = std::fs::remove_dir_all(d);
    }
    let of = |s: &[&str]| s.iter().map(|s| s.to_string()).collect::<Vec<_>>();
    let good = of(&["attested:current_key", "attested:linked_by_current_key"]);
    assert_eq!((plain, by_the_earlier, altered, by_no_ca), (good.clone(), good.clone(), good.clone(), good));
    assert_eq!(by_the_later, of(&["attested:current_key", "attested:own_word"]));
    assert_eq!(with_note, of(&["attested:current_key", "attested:witnessed"]));
    assert_eq!(with_an_old_note, of(&["attested:current_key", "attested:own_word"]), "a thief of the witness's old key could have written it");
    assert_eq!(by_the_witness, of(&["attested:current_key", "attested:linked_by_current_key", "unattested:not_signed"]));
}

fn standing_owned(r: &EvidenceReport) -> Vec<String> {
    r.standing.keys().cloned().collect()
}
