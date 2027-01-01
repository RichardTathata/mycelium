//! **When a CA dates a key**: a clock that ran ahead, two issues at one time, and what a successor CA knows of the keys before it.
use super::issue_list::{self, Issued, ISSUE_LIST_FILE, ISSUE_LOCK_FILE, MOST_STEPS, WAITED};
use super::*;
use crate::config::TlsConfig;
use crate::node_id::NodeId;
use crate::sim_seam::{step_wall_clock_for_test as step, wall_now_ms};
use std::path::{Path, PathBuf};
use std::sync::Arc;

const DAY: u64 = 86_400_000;

fn fresh(tag: &str) -> PathBuf {
    let dir = std::env::temp_dir().join(format!("myc-issue-{tag}-{}-{}", std::process::id(), fastrand::u64(..)));
    std::fs::create_dir_all(&dir).unwrap();
    dir
}

fn id() -> NodeId {
    NodeId::new("127.0.0.1", 9000).unwrap()
}

fn over(dir: &Path) -> TlsConfig {
    TlsConfig { auto_cert_dir: dir.to_path_buf(), ..TlsConfig::default() }
}

fn start(cfg: &TlsConfig) -> Result<NodeTls, String> {
    load_or_generate(cfg, &id(), Arc::default(), Default::default()).map_err(|e| e.to_string())
}

fn first_of(record: &[u8]) -> u64 {
    NodeRecord::parse(record).unwrap().first_issued_ms
}

/// **A node that once started with its clock ahead is believed again as soon as the clock is right**: its key is dated anew, the
/// list says so, and the next key is dated by the clock as well.
///
/// Seen failing first: the key kept the date a day ahead, and the rotation's was a millisecond after it.
#[test]
fn a_node_whose_clock_once_ran_ahead_is_dated_by_the_clock_again() {
    let dir = fresh("ahead");
    step(DAY as i64);
    let ahead = start(&over(&dir)).unwrap();
    step(0);
    let now = wall_now_ms();
    assert!(first_of(&ahead.node_record()) > now + DAY / 2, "setup");
    let again = start(&over(&dir)).unwrap();
    assert_eq!(again.verifying_key_bytes(), ahead.verifying_key_bytes(), "the same key");
    let first = first_of(&again.node_record());
    assert!(first >= now && first <= wall_now_ms(), "DATED AHEAD: {}", utc(first));
    let list = issue_list::read(&dir).unwrap();
    assert_eq!(list.iter().map(|i| i.first_issued_ms).collect::<Vec<_>>(), [first], "and the list agrees");
    let kept = start(&over(&dir)).unwrap();
    assert_eq!(first_of(&kept.node_record()), first, "from then on it stands");
    // Not restarted in between: the rotation's floor is the certificate dated ahead.
    let next = generate_rotation_after(&over(&dir), &id(), Arc::default(), Default::default(), now + DAY).unwrap();
    let next = first_of(&next.node_record);
    assert!(next > first && next <= wall_now_ms() + 1, "THE NEXT KEY IS DATED AHEAD: {}", utc(next));
    std::fs::remove_dir_all(&dir).unwrap();
}

/// **A certificate issued elsewhere and dated ahead is refused at the start**, by its date, and by the check `doctor` makes.
#[test]
fn a_given_certificate_dated_ahead_is_refused_by_its_date() {
    let dir = fresh("given");
    let (ca, node, out) = (dir.join("ca"), dir.join("node"), dir.join("out"));
    mint_ca(&ca).unwrap();
    std::fs::create_dir_all(&node).unwrap();
    std::fs::copy(ca.join("ca-cert.pem"), node.join("ca-cert.pem")).unwrap();
    step(DAY as i64);
    let (cert, key) = issue_node_cert(&ca, &id(), &out).unwrap();
    let cfg = TlsConfig { cert_pem: Some(cert), key_pem: Some(key), ..over(&node) };
    start(&cfg).expect("while the clock agrees");
    step(0);
    let date = utc(wall_now_ms() + DAY);
    for refused in [start(&cfg).map(drop).unwrap_err(), check_identity_files(&cfg, &id()).unwrap_err().to_string()] {
        assert!(refused.contains(&date[..10]) && refused.contains("dated"), "NOT REFUSED BY ITS DATE: {refused}");
    }
    std::fs::remove_dir_all(&dir).unwrap();
}

/// **One entry dated ahead holds up its own name alone.** Another name's certificate is made as ever; for this one the refusal
/// says both what can be wrong and how to go on, and doing that works.
///
/// Seen failing first: nothing could be issued for any name, and the advice was to set a clock that was right.
#[test]
fn an_entry_dated_ahead_holds_up_its_own_name_alone() {
    let dir = fresh("other");
    let ca = dir.join("ca");
    mint_ca(&ca).unwrap();
    step(DAY as i64);
    issue_client_cert(&ca, "fleet", "wrong", &dir.join("a")).unwrap();
    step(0);
    issue_client_cert(&ca, "fleet", "right", &dir.join("b")).expect("HELD UP by another name's entry");
    let refused = issue_client_cert(&ca, "fleet", "wrong", &dir.join("c")).unwrap_err().to_string();
    let entry = issue_list::read(&ca).unwrap().into_iter().find(|i| i.name.ends_with("wrong")).unwrap();
    for says in ["token:fleet/wrong", "this clock is behind", "ran ahead", entry.key_id.as_str(), ISSUE_LIST_FILE] {
        assert!(refused.contains(says), "{says:?} is not in: {refused}");
    }
    let path = ca.join(ISSUE_LIST_FILE);
    let without: String = std::fs::read_to_string(&path).unwrap().lines().filter(|l| !l.contains(&entry.key_id)).map(|l| format!("{l}\n")).collect();
    std::fs::write(&path, without).unwrap();
    issue_client_cert(&ca, "fleet", "wrong", &dir.join("c")).expect("the recovery it names");
    std::fs::remove_dir_all(&dir).unwrap();
}

/// **Issues at one time are dated one after the other**, in the order the list has them.
///
/// Seen failing first: of ten at once, some had one date.
#[test]
fn issues_at_one_time_have_dates_of_their_own() {
    let dir = fresh("at-once");
    let ca = dir.join("ca");
    mint_ca(&ca).unwrap();
    let go = std::sync::Barrier::new(10);
    std::thread::scope(|s| {
        for n in 0..10 {
            let (ca, out, go) = (&ca, dir.join(format!("out-{n}")), &go);
            s.spawn(move || {
                go.wait();
                issue_client_cert(ca, "fleet", "svc", &out).unwrap();
            });
        }
    });
    let dates: Vec<u64> = issue_list::read(&ca).unwrap().iter().map(|i| i.first_issued_ms).collect();
    assert_eq!(dates.len(), 10);
    assert!(dates.windows(2).all(|w| w[0] < w[1]), "ONE DATE FOR TWO KEYS: {dates:?}");
    std::fs::remove_dir_all(&dir).unwrap();
}

/// A new key is dated after the newest its name has had, by a millisecond if the clock is not that far yet.
#[test]
fn a_new_key_is_dated_after_the_newest_its_name_has_had() {
    let dir = fresh("after");
    let ca = dir.join("ca");
    mint_ca(&ca).unwrap();
    let soon = wall_now_ms() + 60_000;
    let had = |name: &str, at| Issued::new(name.into(), "aa".into(), at, u64::MAX);
    issue_list::Held::wait(&ca, issue_list::Asks::Command).unwrap().append(had("token:fleet/svc", soon)).unwrap();
    for name in ["svc", "other"] {
        issue_client_cert(&ca, "fleet", name, &dir.join(name)).unwrap();
    }
    let list = issue_list::read(&ca).unwrap();
    let newest = |name: &str| list.iter().filter(|i| i.name == name).map(|i| i.first_issued_ms).max().unwrap();
    assert_eq!(newest("token:fleet/svc"), soon + 1, "NOT AFTER the key it replaces");
    assert!(newest("token:fleet/other") < soon, "and another name's is dated by the clock");
    std::fs::remove_dir_all(&dir).unwrap();
}

/// **A successor CA knows the keys before it**: a consent key that was replaced under the first CA is refused under the next, too.
///
/// Seen failing first: the successor's list was empty, and it certified the old key as a new one, above the one in its place.
#[test]
fn a_successor_refuses_a_key_replaced_before_it() {
    let dir = fresh("successor");
    let (ca, next) = (dir.join("ca"), dir.join("next"));
    mint_ca(&ca).unwrap();
    let key = || rcgen::KeyPair::generate_for(&rcgen::PKCS_ECDSA_P256_SHA256).unwrap().public_key_pem();
    let (old, new) = (key(), key());
    let issue = |ca: &Path, pem: &str, out: &str| issue_consent_cert(ca, "fleet", "dev", pem, ConsentGrade::ALL[0], &dir.join(out)).map_err(|e| e.to_string());
    issue(&ca, &old, "a").unwrap();
    issue(&ca, &new, "b").unwrap();
    commit_successor(&ca, &next).unwrap();
    let refused = issue(&next, &old, "c");
    assert!(refused.as_ref().is_err_and(|e| e.contains("replaced")), "CERTIFIED AS NEW: {refused:?}");
    issue(&next, &new, "d").expect("the key in use");
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        assert_eq!(std::fs::metadata(next.join(ISSUE_LIST_FILE)).unwrap().permissions().mode() & 0o777, 0o600);
    }
    std::fs::remove_dir_all(&dir).unwrap();
}

/// **Nobody waits for the list without an end**: with another process holding it, a command is refused and names the lock, a node
/// starts and runs, and a node that runs rotates its key without waiting at all. What went without the list is on it later.
///
/// Seen failing first: each of the three waited for as long as the lock was held.
#[test]
fn a_held_issue_list_refuses_a_command_and_stops_no_node() {
    let dir = fresh("held");
    let first = start(&over(&dir)).unwrap();
    let other = std::fs::File::options().write(true).open(dir.join(ISSUE_LOCK_FILE)).unwrap();
    other.lock().unwrap();
    let (tx, done) = std::sync::mpsc::channel();
    let at = dir.clone();
    let asked = std::thread::spawn(move || {
        MOST_STEPS.set(5);
        let issued = issue_node_cert(&at, &NodeId::new("127.0.0.1", 9001).unwrap(), &at.join("out")).map(drop).map_err(|e| e.to_string());
        let started = start(&over(&at)).map(|t| t.verifying_key_bytes());
        WAITED.set(0);
        let rotated = generate_rotation_after(&over(&at), &id(), Arc::default(), Default::default(), 0).map(|m| m.verifying_key).map_err(|e| e.to_string());
        tx.send((issued, started, rotated, WAITED.get())).unwrap();
    });
    let Ok((issued, started, rotated, waited)) = done.recv_timeout(std::time::Duration::from_secs(60)) else {
        panic!("WAITS WITHOUT AN END");
    };
    asked.join().unwrap();
    let refused = issued.unwrap_err();
    assert!(refused.contains(ISSUE_LOCK_FILE) && !refused.contains("Put a whole copy back"), "{refused}");
    assert_eq!(started, Ok(first.verifying_key_bytes()));
    assert!(rotated.is_ok(), "{rotated:?}");
    assert_eq!(waited, 0, "A RUNNING NODE WAITED");
    assert_eq!(issue_list::read(&dir).unwrap().len(), 1, "nobody wrote into a list another process holds");
    drop(other);
    let again = start(&over(&dir)).unwrap();
    assert_eq!(again.verifying_key_bytes(), rotated.unwrap(), "the rotated key");
    let list = issue_list::read(&dir).unwrap();
    assert!(list.len() == 2 && list[1].first_issued_ms > list[0].first_issued_ms, "NOT LISTED: {list:?}");
    std::fs::remove_dir_all(&dir).unwrap();
}

/// **A key the CA revokes is certified no more, and holds nothing up**: not its name's next issue, however far ahead it is dated,
/// and neither this CA nor its successor makes it a certificate again. The list says when and why.
///
/// Seen failing first: the CA had no word of its own on a key, and the one way past an entry dated ahead was to take it out of
/// the file by hand, which let the key be certified again.
#[test]
fn a_key_the_ca_revokes_is_certified_no_more_and_holds_nothing_up() {
    use crate::removal::RevocationKind::{Retired, Stolen};
    let dir = fresh("revoke");
    let (ca, next) = (dir.join("ca"), dir.join("next"));
    mint_ca(&ca).unwrap();
    let issue = |out: &str| issue_node_cert(&ca, &id(), &dir.join(out)).map(|(cert, _)| std::fs::read_to_string(cert).unwrap()).map_err(|e| e.to_string());
    step(DAY as i64);
    let ahead = issue("a").unwrap();
    step(0);
    let list = || issue_list::read(&ca).unwrap();
    let (key, now) = (list()[0].clone(), wall_now_ms());
    let held_up = issue("b").unwrap_err();
    assert!(held_up.contains(&format!("tls revoke --key {}", key.key_id)), "{held_up}");
    let revoke = |ca: &Path, node: &NodeId, key: RevokedKey<'_>, kind, at, why: Option<String>| revoke_node_key(ca, node, key, kind, at, why).map_err(|e| e.to_string());
    // Refused, and nothing on the list.
    let other = NodeId::new("127.0.0.1", 9001).unwrap();
    for (what, refused) in [
        ("still to come on this host", revoke(&ca, &id(), RevokedKey::Named(&key.key_id), Stolen, now + DAY, None)),
        ("has no key", revoke(&ca, &other, RevokedKey::Named(&key.key_id), Stolen, now, None)),
        ("not a certificate of 127.0.0.1:9001", revoke(&ca, &other, RevokedKey::Certificate(&ahead), Stolen, now, None)),
        ("at most 256 bytes", revoke(&ca, &id(), RevokedKey::Named(&key.key_id), Stolen, now, Some("x".repeat(257)))),
    ] {
        assert!(refused.as_ref().is_err_and(|e| e.contains(what)), "{what}: {refused:?}");
    }
    assert_eq!(list(), std::slice::from_ref(&key));
    // By its id, its Ed25519 half and its certificate: one key.
    let half = key.ed25519.clone().unwrap();
    let by = [RevokedKey::Named(&key.key_id), RevokedKey::Named(&half), RevokedKey::Certificate(&ahead)]
        .map(|k| revoke(&ca, &id(), k, Stolen, now - DAY, Some("laptop lost".into())).unwrap());
    assert!(by.iter().all(|r| r.revocation.revoked_key == by[0].revocation.revoked_key && r.revocation.kind == Stolen));
    assert_eq!(ca_revocation::SignedCaRevocation::from_pem(&by[0].to_pem()), Ok(by[0].clone()));
    let said = list()[0].revoked.clone().unwrap();
    assert_eq!((said.as_what.as_str(), said.cut_off_ms, said.reason.as_deref()), ("stolen", now - DAY, Some("laptop lost")));
    assert!(said.at_ms >= now);
    let issued = issue("b").expect("HELD UP: by a key the CA revoked");
    let first = NodeRecord::parse(&node_record::from_pem(&issued).unwrap()).unwrap().first_issued_ms;
    assert!(first <= wall_now_ms() + 1, "DATED AHEAD: after a revoked key's date");
    // Before the key was made it cannot have been stolen; but a key dated ahead keeps the time it was given.
    assert_eq!(by[0].end().stolen, Some(crate::hlc::pack(now - DAY, 0)));
    let raised = revoke(&ca, &id(), RevokedKey::Certificate(&issued), Stolen, now - DAY, None).unwrap();
    assert_eq!(raised.end().stolen, Some(crate::hlc::pack(first, 0)), "NOT RAISED: a time before the key was first certified");
    assert_eq!(list().last().unwrap().revoked.as_ref().unwrap().cut_off_ms, first, "and the list says it");
    // A node that signs for itself with that key beside the CA, and beside its successor.
    commit_successor(&ca, &next).unwrap();
    for ca in [&ca, &next] {
        std::fs::copy(dir.join("a/127_0_0_1_9000.key.pem"), ca.join("127_0_0_1_9000.key")).unwrap();
        let refused = start(&over(ca)).map(drop);
        assert!(refused.as_ref().is_err_and(|e| e.contains("the CA revoked this key")), "CERTIFIED AGAIN: {refused:?}");
    }
    // One no longer in the list, by its certificate; and as retired.
    std::fs::remove_file(ca.join(ISSUE_LIST_FILE)).unwrap();
    assert!(revoke(&ca, &id(), RevokedKey::Named(&key.key_id), Retired, now, None).unwrap_err().contains("--cert"));
    let r = revoke(&ca, &id(), RevokedKey::Certificate(&ahead), Retired, now, None).unwrap();
    assert_eq!(r.end(), crate::removal::KeyEnd::retired(crate::hlc::pack(now, 0)));
    assert!(list()[0].revoked.is_some());
    std::fs::remove_dir_all(&dir).unwrap();
}

/// **A certificate made again is the same key's, with the same first issue and a later end**: a node's with its endorsement, a
/// client's, and a consent key's with its grade; from one that has ended too, and from one the list no longer has.
///
/// Refused: one whose key was replaced, or that the CA revoked, or that the fleet ended; another CA's; one dated ahead of the
/// clock; a file that holds none. A refusal adds nothing to the list.
#[test]
fn a_certificate_is_made_again_for_the_same_key_and_for_no_ended_one() {
    let dir = fresh("again");
    let (ca, other) = (dir.join("ca"), dir.join("other"));
    mint_ca(&ca).unwrap();
    mint_ca(&other).unwrap();
    let now = wall_now_ms();
    let read = |p: &Path| std::fs::read_to_string(p).unwrap();
    let short = |ends: u64, f: &dyn Fn() -> PathBuf| read(&with_not_after_for_test(ends, f));
    let renew = |ca: &Path, pem: &str| with_not_after_for_test(now + 90 * DAY, || renew_certificate(ca, pem, &|_, _| None)).map_err(|e| e.to_string());
    let p256 = rcgen::KeyPair::generate_for(&rcgen::PKCS_ECDSA_P256_SHA256).unwrap().public_key_pem();
    let node = short(now + DAY / 24, &|| issue_node_cert(&ca, &id(), &dir.join("n")).unwrap().0);
    let client = short(now + DAY, &|| issue_client_cert(&ca, "fleet", "svc", &dir.join("c")).unwrap().0);
    let consent = short(now + DAY, &|| issue_consent_cert(&ca, "fleet", "dev", &p256, ConsentGrade::ALL[1], &dir.join("p")).unwrap());
    let list = || issue_list::read(&ca).unwrap();
    let before = list();
    // The node's has ended, and the list is lost.
    step(DAY as i64 / 2);
    std::fs::remove_file(ca.join(ISSUE_LIST_FILE)).unwrap();
    for (pem, name) in [(&node, "node:127.0.0.1:9000"), (&client, "token:fleet/svc"), (&consent, "consent:fleet/dev")] {
        let r = renew(&ca, pem).unwrap();
        let was = before.iter().find(|i| i.name == name).unwrap();
        assert_eq!((r.name.as_str(), r.first_issued_ms, r.ends_ms / 1_000), (name, was.first_issued_ms, (now + 90 * DAY) / 1_000));
        assert!(r.ended_ms < r.ends_ms);
        let listed = list().into_iter().find(|i| i.name == name).unwrap();
        assert_eq!((&listed.key_id, listed.first_issued_ms, listed.not_after_ms), (&was.key_id, was.first_issued_ms, r.ends_ms), "{name}: the same key, on the list");
        let (old, new) = (node_record::from_pem(pem).unwrap(), node_record::from_pem(&r.pem).unwrap());
        if let Ok(new) = NodeRecord::parse(&new) {
            assert_eq!(new.pair(), NodeRecord::parse(&old).unwrap().pair(), "both halves");
            new.check_endorsement(&fleet_profile(&der_in(&read(&ca.join("ca-cert.pem")))).unwrap()).unwrap();
        } else if let Some(new) = consent_identity(&new) {
            let old = consent_identity(&old).unwrap();
            assert_eq!((new.point, new.grade), (old.point, old.grade));
        } else {
            assert_eq!(client_identity(&new).unwrap().key, client_identity(&old).unwrap().key);
        }
    }
    let kept = list();
    // The node starts with what was made, beside the key file it has.
    let made = renew(&ca, &node).unwrap();
    let own = dir.join("own");
    std::fs::create_dir_all(&own).unwrap();
    std::fs::write(own.join("cert.pem"), &made.pem).unwrap();
    std::fs::copy(ca.join("ca-cert.pem"), own.join("ca-cert.pem")).unwrap();
    let cfg = TlsConfig { cert_pem: Some(own.join("cert.pem")), key_pem: Some(dir.join("n/127_0_0_1_9000.key.pem")), ..over(&own) };
    start(&cfg).expect("the renewed certificate and the old key file");
    // Refused.
    assert!(renew(&other, &node).unwrap_err().contains("did not issue it"));
    assert!(renew(&ca, &read(&ca.join("ca-cert.pem"))).is_err(), "the CA's own");
    assert!(renew(&ca, "nothing").is_err());
    let ended = renew_certificate(&ca, &node, &|n, _| (*n == id()).then(|| "its key was revoked".into())).unwrap_err().to_string();
    assert!(ended.contains("its key was revoked"), "{ended}");
    step(0);
    step(-(DAY as i64));
    assert!(renew(&ca, &client).unwrap_err().contains("this certificate is not renewed: it is dated"), "dated ahead of the clock");
    step(DAY as i64 / 2);
    assert_eq!(list().len(), kept.len(), "a refusal lists nothing");
    let replaced = issue_node_cert(&ca, &id(), &dir.join("n2")).unwrap().0;
    assert!(renew(&ca, &node).unwrap_err().contains("replaced"), "CERTIFIED AGAIN: a key that was replaced");
    revoke_node_key(&ca, &id(), RevokedKey::Certificate(&read(&replaced)), crate::removal::RevocationKind::Stolen, now, None).unwrap();
    assert!(renew(&ca, &read(&replaced)).unwrap_err().contains("revoked"), "CERTIFIED AGAIN: a key the CA revoked");
    step(0);
    std::fs::remove_dir_all(&dir).unwrap();
}

/// Of two certificates of one key the one with the earlier first issue stands, though it ends sooner; and of two that agree on it the
/// one that ends last. So no certificate made again raises a key's rank, and none lowers it.
#[test]
fn the_earlier_first_issue_stands_over_the_later_end() {
    let dir = fresh("stands");
    mint_ca(&dir).unwrap();
    let now = wall_now_ms();
    let first = issue_node_cert(&dir, &id(), &dir.join("n")).unwrap().0;
    let first = node_record::from_pem(&std::fs::read_to_string(first).unwrap()).unwrap();
    let pair = NodeRecord::parse(&first).unwrap().pair().unwrap();
    let made = |first_ms: u64, ends: u64| with_not_after_for_test(now + ends * DAY, || issue_node_cert_for_key(&dir, &id(), &pair, Some(first_ms), 0)).unwrap();
    let over = |a: &[u8], b: &[u8]| stands_over(&NodeRecord::parse(a).unwrap(), &NodeRecord::parse(b).unwrap());
    let (early, late, longer) = (made(now - 2 * DAY, 10), made(now - DAY, 100), made(now - 2 * DAY, 20));
    assert!(over(&early, &late) && !over(&late, &early), "the later end over the earlier first issue");
    assert!(over(&longer, &early) && !over(&early, &longer) && !over(&early, &early));
    std::fs::remove_dir_all(&dir).unwrap();
}

fn der_in(pem: &str) -> rustls::pki_types::CertificateDer<'static> {
    use rustls::pki_types::pem::PemObject;
    rustls::pki_types::CertificateDer::from_pem_slice(pem.as_bytes()).unwrap()
}

/// **A peer's ended certificate is refused by that name**, at whichever end of the connection reads it, and only where a trusted CA
/// issued it: one that another CA made in this fleet's name is refused as before, and counted under no end.
///
/// Seen failing first: the refusal was counted under no reason.
#[test]
fn an_ended_certificate_is_refused_by_that_name() {
    use crate::bounds::HandshakeRefusal::Ended;
    use rustls::pki_types::UnixTime;
    let dir = fresh("named");
    let (ca, other) = (dir.join("ca"), dir.join("other"));
    let node = start(&over(&ca)).unwrap();
    mint_ca(&other).unwrap();
    let peer = NodeId::new("127.0.0.1", 9001).unwrap();
    let hour = wall_now_ms() + DAY / 24;
    let made = |ca: &Path, out: &str| der_in(&std::fs::read_to_string(with_not_after_for_test(hour, || issue_node_cert(ca, &peer, &dir.join(out))).unwrap().0).unwrap());
    let (ours, theirs) = (made(&ca, "p"), made(&other, "q"));
    let later = UnixTime::since_unix_epoch(std::time::Duration::from_millis(hour + 1_000));
    let name = rustls::pki_types::ServerName::try_from("127.0.0.1").unwrap();
    let dialled = |cert: &rustls::pki_types::CertificateDer<'_>, at| node.fleet_server_verifier().verify_server_cert(cert, &[], &name, &[], at).map(drop);
    let count = || node.standing_for_test().handshakes_refused_at(Ended);
    assert!(dialled(&ours, UnixTime::now()).is_ok() && count() == 0, "setup");
    let refused = dialled(&ours, later).unwrap_err();
    assert!(matches!(refused, rustls::Error::InvalidCertificate(rustls::CertificateError::Expired | rustls::CertificateError::ExpiredContext { .. })), "{refused:?}");
    assert_eq!(count(), 1, "UNNAMED: an ended certificate");
    assert!(dialled(&theirs, later).is_err());
    assert_eq!(count(), 1, "another CA's was counted as ended");
    std::fs::remove_dir_all(&dir).unwrap();
}

/// **A certificate lasts 365 days and never outlives its CA, which lasts ten years**: a node's, a service's and a consent key's, issued or renewed.
/// In a CA's last year each ends with it, and after that nothing is certified.
///
/// Seen failing first: each ended in 2099, the CA with them.
#[test]
fn a_certificate_lasts_a_year_and_ends_with_its_ca_at_the_latest() {
    let dir = fresh("year");
    let ca = dir.join("ca");
    let now = wall_now_ms();
    mint_ca(&ca).unwrap();
    let read = |p: &Path| std::fs::read_to_string(p).unwrap();
    let ends = |pem: &str| cert_not_after_ms(&der_in(pem)).unwrap();
    let ca_ends = ends(&read(&ca.join("ca-cert.pem")));
    assert!((CA_LIFETIME_MS - 1_000..CA_LIFETIME_MS + 60_000).contains(&(ca_ends - now)), "{}", utc(ca_ends));
    let p256 = rcgen::KeyPair::generate_for(&rcgen::PKCS_ECDSA_P256_SHA256).unwrap().public_key_pem();
    let all = |at: &str| {
        let out = dir.join(at);
        [
            issue_node_cert(&ca, &NodeId::new("127.0.0.1", 9000 + at.len() as u16).unwrap(), &out).map(|(cert, _)| cert),
            issue_client_cert(&ca, "fleet", at, &out).map(|(cert, _)| cert),
            issue_consent_cert(&ca, "fleet", at, &p256, ConsentGrade::ALL[1], &out),
        ]
        .map(|made| made.map(|p| read(&p)).map_err(|e| e.to_string()))
    };
    let first = all("a").map(Result::unwrap);
    for pem in &first {
        assert!((CERT_LIFETIME_MS - 1_000..CERT_LIFETIME_MS + 60_000).contains(&(ends(pem) - now)), "{}", utc(ends(pem)));
    }
    let renew = |pem: &str| renew_certificate(&ca, pem, &|_, _| None).map_err(|e| e.to_string());
    // A hundred days before the CA's end.
    step((ca_ends - now - 100 * DAY) as i64);
    for pem in all("bb").map(Result::unwrap).iter().chain(&first.iter().map(|old| renew(old).unwrap().pem).collect::<Vec<_>>()) {
        assert_eq!(ends(pem), ca_ends, "with the CA");
        assert_eq!(renew(pem).unwrap().ends_ms, ca_ends, "and a renewal makes it no longer");
    }
    step((ca_ends - now + DAY) as i64);
    let listed = issue_list::read(&ca).unwrap();
    for refused in all("ccc").into_iter().chain(first.iter().map(|old| renew(old).map(|r| r.pem))) {
        let why = refused.expect_err("nothing is certified past the CA's end");
        assert!(why.contains(&format!("the fleet's CA ended {}", utc(ca_ends))), "{why}");
    }
    step(0);
    assert_eq!(issue_list::read(&ca).unwrap(), listed, "and nothing is listed");
    let _ = std::fs::remove_dir_all(&dir);
}

/// **A node does not start under a certificate that has ended**, and the refusal says what an operator needs at the first node of a fleet that stood
/// still for more than a year: when it ended, what this host's clock says, and a renewal that asks nothing of a running node. That renewal is
/// done here with no node running, and the node starts with the key it had. A clock that is wrong is read from the same words: a year ahead it
/// reads as ended, and a clock set right again starts the node; years behind, as a certificate not yet valid.
///
/// Seen failing first: the node started, and no peer believed it.
#[test]
fn a_node_does_not_start_under_a_certificate_that_has_ended() {
    let dir = fresh("ended");
    let (ca, own) = (dir.join("ca"), dir.join("own"));
    mint_ca(&ca).unwrap();
    let (cert, key) = issue_node_cert(&ca, &id(), &own).unwrap();
    std::fs::copy(ca.join("ca-cert.pem"), own.join("ca-cert.pem")).unwrap();
    let cfg = TlsConfig { cert_pem: Some(cert.clone()), key_pem: Some(key), ..over(&own) };
    start(&cfg).expect("while it is good");
    step(366 * DAY as i64);
    let ended = start(&cfg).map(|_| ()).expect_err("it has ended").to_string();
    let checked = check_identity_files(&cfg, &id()).expect_err("and before anything is opened").to_string();
    let now = utc(wall_now_ms());
    for said in ["127_0_0_1_9000.cert.pem", " ended ", "this host's clock says", &now[..13], "If the clock is wrong", "mycelium tls renew --ca-dir", "--without-revocations"] {
        assert!(ended.contains(said) && checked.contains(said), "{said:?} is not in: {ended}");
    }
    // The clock was wrong.
    step(0);
    start(&cfg).expect("with the clock set right");
    step(-3 * 365 * DAY as i64);
    let early = start(&cfg).map(|_| ()).expect_err("dated ahead").to_string();
    assert!(early.contains("is dated") && early.contains("this host's clock says"), "{early}");
    // It was right, and every node of the fleet is down.
    step(366 * DAY as i64);
    let made = renew_certificate(&ca, &std::fs::read_to_string(&cert).unwrap(), &|_, _| None).unwrap();
    std::fs::write(&cert, &made.pem).unwrap();
    start(&cfg).expect("renewed, with the key it had");
    // And where the CA has ended as well, a renewal is no way out, and is not offered.
    step(CA_LIFETIME_MS as i64 + 2 * DAY as i64);
    let both = start(&cfg).map(|_| ()).expect_err("both have ended").to_string();
    step(0);
    let _ = std::fs::remove_dir_all(&dir);
    assert!(both.contains("the fleet's CA has ended too") && !both.contains("tls renew"), "{both}");
}

/// **A node with the CA's key beside it renews its certificate itself**: at a start after the end, for the key it has. And a start with the clock
/// a year ahead costs nothing once the clock is right: the certificate made then is dated ahead, which no peer believes, so the
/// next start makes another.
///
/// Seen failing first, the second: the certificate dated ahead was kept until its date, for a year.
#[test]
fn a_node_beside_its_ca_renews_itself_and_keeps_no_certificate_dated_ahead() {
    let dir = fresh("beside");
    let cfg = over(&dir);
    let of = |tls: &NodeTls| {
        let record = tls.node_record();
        let r = NodeRecord::parse(&record).unwrap();
        (r.pair(), r.first_issued_ms, r.identity.issued_ms.unwrap(), record_ends_ms(&record).unwrap())
    };
    let first = of(&start(&cfg).unwrap());
    step(400 * DAY as i64);
    let next = of(&start(&cfg).expect("its certificate ended, and it holds the CA's key"));
    let then = wall_now_ms();
    step(0);
    let right = of(&start(&cfg).unwrap());
    let now = wall_now_ms();
    let _ = std::fs::remove_dir_all(&dir);
    assert_eq!((&next.0, next.1), (&first.0, first.1), "the same key, first certified when it was");
    assert!(next.3 > then + 364 * DAY, "{}", utc(next.3));
    assert!(right.2 <= now && right.3 > now + 364 * DAY, "KEPT: dated {}, at {}", utc(right.2), utc(now));
    assert_eq!((&right.0, right.1), (&first.0, first.1));
}
