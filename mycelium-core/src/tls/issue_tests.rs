//! **When a CA dates a key**: a clock that ran ahead, two issues at one time, and what a successor CA knows of the keys before it.
use super::issue_list::{self, Issued, ISSUE_LIST_FILE};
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
    issue_list::Held::wait(&ca, false).unwrap().append(had("token:fleet/svc", soon)).unwrap();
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
