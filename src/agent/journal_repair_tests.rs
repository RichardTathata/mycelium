//! R1 of `docs/plans/realignment-repairs.md`: the journal truncates its torn tail before the first
//! append, owns its file, writes each frame in one call, and stops after a failed append.
//!
//! Every test here was written first and seen to fail on the unrepaired code (the commit says
//! which). The shapes are the external review's F02 and F12 probes, inverted.

use super::*;

fn dir(tag: &str) -> PathBuf {
    let d = std::env::temp_dir().join(format!(
        "mycelium-journal-repair-{tag}-{}-{}",
        std::process::id(),
        fastrand::u64(..)
    ));
    let _ = std::fs::remove_dir_all(&d);
    std::fs::create_dir_all(&d).expect("create temp dir");
    d
}

/// One complete record `one`, then a frame claiming `claims` bytes with only `present` of them —
/// the shape a crash mid-append leaves.
fn torn(path: &Path, claims: u32, present: &[u8]) {
    let mut bytes = super::frame(b"one").unwrap();
    bytes.extend_from_slice(&super::frame(&vec![0; claims as usize]).unwrap()[..super::HEADER]);
    bytes.extend_from_slice(present);
    std::fs::write(path, bytes).expect("write the torn journal");
}

/// **F02, the probe inverted.** A torn frame on disk, then two acknowledged appends, then a
/// restart: both acknowledged records are readable, at the sequence numbers their receipts named.
///
/// On the unrepaired code the appends land *behind* the torn frame, whose claimed length then
/// swallows them: the reader returns `["one", "hi\x05\0\0\0aft"]` — a garbled record — and neither
/// acknowledged record exists anywhere.
#[tokio::test]
async fn an_append_after_a_torn_tail_is_readable_after_a_restart() {
    let d = dir("torn-append");
    let path = d.join("evidence.log");
    torn(&path, 9, b"hi");

    let j = Journal::open(&path, "test/journal").unwrap();
    assert_eq!(
        std::fs::metadata(&path).unwrap().len(),
        31,
        "open truncates the torn frame before any append"
    );
    let a = j.append(b"after".to_vec()).await.expect("appended");
    let b = j.append(b"second".to_vec()).await.expect("appended");
    assert_eq!((a.seq, b.seq), (1, 2));
    assert_eq!(a.durability, LocalDurability::OnDisk);
    drop(j);

    let records = read_journal(&path).unwrap();
    assert_eq!(
        records,
        vec![b"one".to_vec(), b"after".to_vec(), b"second".to_vec()],
        "every acknowledged record is readable after the restart, in order"
    );
    let j = Journal::open(&path, "test/journal").unwrap();
    assert_eq!(j.append(b"third".to_vec()).await.unwrap().seq, 3);
    let _ = std::fs::remove_dir_all(&d);
}

/// A crash can land inside the 28-byte header too. Those bytes are a torn tail, not a
/// clean end, and `open` removes them the same way.
#[tokio::test]
async fn a_partial_length_prefix_is_a_torn_tail_too() {
    let d = dir("partial-prefix");
    let path = d.join("evidence.log");
    let mut bytes = super::frame(b"one").unwrap();
    bytes.extend_from_slice(&super::frame(b"after").unwrap()[..15]);
    std::fs::write(&path, bytes).unwrap();

    let j = Journal::open(&path, "test/journal").unwrap();
    assert_eq!(std::fs::metadata(&path).unwrap().len(), 31);
    let a = j.append(b"after".to_vec()).await.unwrap();
    assert_eq!(a.seq, 1);
    drop(j);
    assert_eq!(read_journal(&path).unwrap(), vec![b"one".to_vec(), b"after".to_vec()]);
    let _ = std::fs::remove_dir_all(&d);
}

/// **F12.** A second handle on the same path in the same process is refused while the first is
/// open, and admitted once it closes — with the sequence continued, not restarted.
#[tokio::test]
async fn a_second_owner_in_the_same_process_is_refused_until_the_first_closes() {
    let d = dir("same-process");
    let path = d.join("evidence.log");

    let first = Journal::open(&path, "test/journal").unwrap();
    first.append(b"one".to_vec()).await.unwrap();

    let err = match Journal::open(&path, "test/journal") {
        Err(e) => e,
        Ok(_) => panic!("a second owner must be refused while the first holds the journal"),
    };
    assert_eq!(err.kind(), std::io::ErrorKind::WouldBlock, "{err}");
    assert!(err.to_string().contains("evidence.log"), "the refusal names the journal: {err}");

    drop(first);
    let again = Journal::open(&path, "test/journal").expect("the lock is released on close");
    assert_eq!(again.append(b"two".to_vec()).await.unwrap().seq, 1);
    let _ = std::fs::remove_dir_all(&d);
}

/// **F12, across processes.** The lock is the OS's, so a second *process* is refused as well. The
/// child is this test binary running [`child_holds_the_journal_lock`] under an environment
/// variable; it opens the journal, prints a line, and holds until it is killed.
#[tokio::test]
async fn a_second_owner_in_another_process_is_refused() {
    use std::io::BufRead as _;
    let d = dir("cross-process");
    let path = d.join("evidence.log");

    let mut child = std::process::Command::new(std::env::current_exe().unwrap())
        .args(["--exact", "agent::journal::repair_tests::child_holds_the_journal_lock", "--nocapture"])
        .env("MYCELIUM_JOURNAL_LOCK_CHILD", &path)
        .stdout(std::process::Stdio::piped())
        .stderr(std::process::Stdio::null())
        .spawn()
        .expect("spawn the child");
    let stdout = child.stdout.take().unwrap();
    let mut lines = std::io::BufReader::new(stdout).lines();
    let ready = loop {
        match lines.next() {
            Some(Ok(l)) if l.contains("holding") => break true,
            Some(Ok(_)) => continue,
            _ => break false,
        }
    };
    assert!(ready, "the child reported holding the journal");

    let refused = Journal::open(&path, "test/journal");
    let _ = child.kill();
    let _ = child.wait();
    let err = match refused {
        Err(e) => e,
        Ok(_) => panic!("a second process must be refused while the child holds the journal"),
    };
    assert_eq!(err.kind(), std::io::ErrorKind::WouldBlock, "{err}");

    let after = Journal::open(&path, "test/journal").expect("released when the child died");
    assert_eq!(after.append(b"x".to_vec()).await.unwrap().seq, 0);
    let _ = std::fs::remove_dir_all(&d);
}

/// The child half of the test above. A no-op unless the parent set the variable.
#[tokio::test]
async fn child_holds_the_journal_lock() {
    let Ok(path) = std::env::var("MYCELIUM_JOURNAL_LOCK_CHILD") else { return };
    let _held = Journal::open(&path, "test/journal").expect("the child opens the journal");
    println!("holding {path}");
    // Held until the parent kills this process. A bound so a stray child cannot outlive a run.
    tokio::time::sleep(std::time::Duration::from_secs(30)).await;
}

/// A failed append leaves the file's end unknown — here, a length prefix with no body — so the
/// writer refuses every later append by name instead of acknowledging a record behind it. A
/// reopen scans, truncates the partial frame, and the journal is whole again.
///
/// Seen failing with the poisoning line removed: the third append is acknowledged `OnDisk` at
/// `seq 1`, and after the reopen the reader returns `["one"]` — the acknowledged record gone.
#[tokio::test]
async fn a_failed_append_poisons_the_writer_until_a_reopen_repairs_the_file() {
    use std::sync::atomic::{AtomicBool, Ordering};
    let d = dir("poison");
    let path = d.join("evidence.log");
    let fault = Arc::new(AtomicBool::new(false));
    let j = Journal::open_with_fault(&path, "test/journal", Arc::clone(&fault)).unwrap();
    j.append(b"one".to_vec()).await.unwrap();

    fault.store(true, Ordering::SeqCst);
    let failed = j.append(b"two".to_vec()).await.unwrap_err();
    assert!(matches!(failed, JournalError::Failed(_)), "{failed:?}");
    let poisoned = j.append(b"three".to_vec()).await.unwrap_err();
    assert!(
        matches!(&poisoned, JournalError::Failed(m) if m.contains("poisoned")),
        "every later append is refused by name: {poisoned:?}"
    );
    drop(j);
    assert_eq!(std::fs::metadata(&path).unwrap().len(), 31 + 4, "the partial frame is on disk");

    let j = Journal::open(&path, "test/journal").expect("the reopen repairs the file");
    assert_eq!(std::fs::metadata(&path).unwrap().len(), 31, "the partial frame is gone");
    let a = j.append(b"four".to_vec()).await.unwrap();
    assert_eq!(a.seq, 1, "the failed and refused appends took no sequence numbers");
    drop(j);
    assert_eq!(read_journal(&path).unwrap(), vec![b"one".to_vec(), b"four".to_vec()]);
    let _ = std::fs::remove_dir_all(&d);
}

/// Until whoever had the journal at `path` has let go of it: its writer does so a moment after its last answer.
#[cfg(feature = "compliance")]
async fn released(path: &Path) {
    for _ in 0..400 {
        if acquire_ownership(path).is_ok() {
            return;
        }
        tokio::time::sleep(std::time::Duration::from_millis(10)).await;
    }
    panic!("nobody let go of {}", path.display());
}

/// **A journal started anew holds what it is given and nothing of the old file** (#1088), not even a whole frame that reads
/// back: after a failed fsync such a frame may not be on the disk. The file is replaced only once the new one is synced; while
/// another handle owns the journal, or the new file cannot be written, the old one stays as it was.
#[cfg(feature = "compliance")]
#[tokio::test]
async fn a_journal_started_anew_holds_what_it_is_given_and_nothing_of_the_old_file() {
    let d = dir("anew");
    let path = d.join("head.journal");
    let fault = Arc::new(std::sync::atomic::AtomicBool::new(false));
    let old = Journal::open_with_fault(&path, "test/journal", Arc::clone(&fault)).unwrap();
    old.append(b"one".to_vec()).await.unwrap();
    old.append(b"two".to_vec()).await.unwrap();
    fault.store(true, std::sync::atomic::Ordering::SeqCst);
    old.append(b"three".to_vec()).await.unwrap_err();
    let before = std::fs::read(&path).unwrap();
    let which = Arc::clone(old.which());
    let anew = |records: &[&[u8]], hooks| Journal::open_anew(&path, "test/journal", &records.iter().map(|r| r.to_vec()).collect::<Vec<_>>(), hooks, &true.into(), &which);

    let owned = anew(&[b"one"], Hooks::default()).err().expect("the old handle owns it");
    assert_eq!((owned.kind(), std::fs::read(&path).unwrap()), (std::io::ErrorKind::WouldBlock, before.clone()));
    drop(old);
    released(&path).await;
    let in_the_way = compact_path(&path);
    std::fs::create_dir_all(in_the_way.join("x")).unwrap();
    assert!(anew(&[b"one"], Hooks::default()).is_err(), "the new file cannot be written");
    assert_eq!(std::fs::read(&path).unwrap(), before);
    std::fs::remove_dir_all(&in_the_way).unwrap();

    // One that fails after its rename has replaced the file, and the next try knows it again.
    let stopped = anew(&[b"one"], Hooks { crash: Some(Arc::new(2.into())), ..Hooks::default() }).err().expect("stopped after its rename");
    assert!(stopped.to_string().contains("after its rename"), "{stopped}");
    let (tx, rx) = std::sync::mpsc::channel();
    let j = anew(&[b"one"], Hooks { trace: Some(tx), ..Hooks::default() }).unwrap();
    // The directories above it are synced too, as at every open.
    let steps: Vec<_> = rx.try_iter().map(|(op, _)| op).filter(|op| *op != "dir.sync").collect();
    assert_eq!(steps, ["compact.sync", "anew.rename", "file.sync", "parent.sync"], "synced, renamed, and the name synced, before the first append");
    assert_eq!(j.append(b"four".to_vec()).await.unwrap().seq, 1);
    drop(j);
    assert_eq!(read_journal(&path).unwrap(), [b"one".to_vec(), b"four".to_vec()], "`two` read back and is gone all the same");
    drop(anew(&[], Hooks::default()).unwrap());
    assert!(read_journal(&path).unwrap().is_empty(), "with nothing to say it is empty");
    let _ = std::fs::remove_dir_all(&d);
}

/// **A compaction replaces only the file its writer writes to** (#1088): another of that name, under the mount point of an unmounted
/// volume, stays as it is. Seen failing first: the other was compacted, and the writer went on in it.
#[cfg(unix)]
#[tokio::test]
async fn a_compaction_leaves_another_file_of_that_name_alone() {
    let d = dir("compact-other");
    let (vol, away) = (d.join("volume"), d.join("away"));
    let path = vol.join("head.journal");
    let j = Journal::open(&path, "test/journal").unwrap();
    for r in ["one", "two"] {
        j.append(r.into()).await.unwrap();
    }
    std::fs::create_dir_all(d.join("under")).unwrap();
    std::fs::copy(&path, d.join("under").join("head.journal")).unwrap();
    std::fs::rename(&vol, &away).unwrap();
    std::fs::rename(d.join("under"), &vol).unwrap();
    let old = std::fs::read(&path).unwrap();
    let said = j.rewrite(Box::new(|r: &[u8]| r != b"one")).await;
    j.append(b"three".to_vec()).await.expect_err("no start reads what is written now");
    let (other, own) = (std::fs::read(&path).unwrap(), read_journal(&away.join("head.journal")).unwrap());
    let _ = std::fs::remove_dir_all(&d);
    assert!(matches!(&said, Ok(RewriteOutcome::Unchanged(why)) if why.contains("another file")), "{said:?}");
    assert_eq!((other == old, own), (true, vec![b"one".to_vec(), b"two".to_vec(), b"three".to_vec()]));
}

/// **A record is on disk only where a start will read it**: once another file has the journal's name, or none has, an append is refused
/// as after a failed write, and so is every later one. Seen failing first: each was acknowledged, and a start read none.
#[cfg(unix)]
#[tokio::test]
async fn an_append_to_a_file_that_lost_its_name_is_refused() {
    for case in ["moved away", "a copy in its place", "its directory moved away"] {
        let d = dir("lost-name");
        let path = d.join("volume").join("a.journal");
        let j = Journal::open(&path, "test/journal").unwrap();
        j.append(b"one".to_vec()).await.unwrap();
        match case {
            "moved away" => std::fs::rename(&path, d.join("away")).unwrap(),
            "a copy in its place" => {
                std::fs::copy(&path, d.join("copy")).unwrap();
                std::fs::rename(d.join("copy"), &path).unwrap();
            }
            _ => std::fs::rename(d.join("volume"), d.join("away")).unwrap(),
        }
        let said = [j.append(b"two".to_vec()).await, j.append(b"three".to_vec()).await];
        let _ = std::fs::remove_dir_all(&d);
        for (said, why) in said.into_iter().zip([if case == "a copy in its place" { "another file is there" } else { "is not there" }, "poisoned"]) {
            assert!(matches!(&said, Err(JournalError::Failed(e)) if e.contains(why)), "{case}: {said:?}");
        }
    }
}

/// **None of the memories that rest on a journal says a record is kept once its file is moved away**: the uses of grants, the answers to
/// grant requests, and the evidence. Seen failing first: each did, and after a restart the second use of a grant was unknown.
#[cfg(all(feature = "compliance", unix))]
#[tokio::test]
async fn no_memory_keeps_a_record_in_a_file_moved_away() {
    use crate::agent::evidence_journal::{EvidenceJournal, EvidenceProfile};
    use crate::agent::{grant_spent, grant_use::GrantUseLedger};
    let d = dir("moved-memories");
    let now = 1_794_700_000_000;
    let (uses, answers, evidence) = (GrantUseLedger::default(), grant_spent::SpentDecisions::default(), EvidenceJournal::open(d.join("evidence"), EvidenceProfile::Strict).unwrap());
    uses.open_journal(&d.join("uses"), now).unwrap();
    answers.open_journal(&d.join("answers"), now).unwrap();
    let mut said = Vec::new();
    for n in ["1", "2"] {
        said.push([
            uses.record_use(&format!("grant/h/{n}/used/gateway"), n, now, now + 300_000).await.is_ok(),
            answers.record(&format!("grant/h/{n}"), grant_spent::Answer::Refused, now + 300_000, now).await.is_ok(),
            evidence.append(n.into()).await.is_ok(),
        ]);
        for file in ["uses", "answers", "evidence"] {
            let _ = std::fs::rename(d.join(file), d.join(format!("{file}.away")));
        }
    }
    let known = uses.own("grant/h/2/used/gateway").is_some();
    let _ = std::fs::remove_dir_all(&d);
    assert_eq!((said, known), (vec![[true; 3], [false; 3]], false));
}

/// **A file system that gives a file another number with another name** stops neither a compaction nor a new start, and the journal goes on
/// in the file. Seen failing first: no new start ever succeeded.
#[cfg(feature = "compliance")]
#[tokio::test]
async fn a_file_renumbered_by_its_rename_is_still_the_journals() {
    let d = dir("renumbered");
    let path = d.join("a.journal");
    let renumbers = || Hooks { crash: Some(Arc::new(3.into())), ..Hooks::default() };
    let j = Journal::open_inner(&path, "test/journal", renumbers()).unwrap();
    for r in ["one", "two"] {
        j.append(r.into()).await.unwrap();
    }
    assert!(matches!(j.rewrite(Box::new(|r: &[u8]| r != b"one")).await, Ok(RewriteOutcome::Done(_))));
    j.append(b"three".to_vec()).await.expect("after a compaction");
    let which = Arc::clone(j.which());
    drop(j);
    let j = Journal::open_anew(&path, "test/journal", &[b"kept".to_vec()], renumbers(), &true.into(), &which).expect("a new start");
    j.append(b"four".to_vec()).await.expect("after a new start");
    drop(j);
    assert_eq!(read_journal(&path).unwrap(), [b"kept".to_vec(), b"four".to_vec()]);
    let _ = std::fs::remove_dir_all(&d);
}

/// **A compaction that fails after its rename leaves a file the next start anew knows** (#1088): the writer is poisoned, and the file
/// of that name is the journal's own.
#[cfg(feature = "compliance")]
#[tokio::test]
async fn a_journal_starts_anew_after_a_compaction_that_failed_past_its_rename() {
    let d = dir("compact-then-anew");
    let path = d.join("head.journal");
    let old = Journal::open_with_crash(&path, "test/journal", Arc::new(2.into()), None).unwrap();
    for r in ["one", "two"] {
        old.append(r.into()).await.unwrap();
    }
    old.rewrite(Box::new(|r: &[u8]| r != b"one")).await.unwrap_err();
    let which = Arc::clone(old.which());
    drop(old);
    released(&path).await;
    let anew = Journal::open_anew(&path, "test/journal", &[b"two".to_vec()], Hooks::default(), &true.into(), &which).map(drop);
    let _ = std::fs::remove_dir_all(&d);
    assert!(anew.is_ok(), "{anew:?}");
}

/// **Every writer of a journal lays a record out alike**: an append, a compaction, and a new start after a failed append and after a compaction. What each left
/// is the frames of its records, byte for byte, and reads back.
#[cfg(feature = "compliance")]
#[tokio::test]
async fn whatever_wrote_a_journal_it_reads_back() {
    let d = dir("every-writer");
    let path = d.join("head.journal");
    let holds = |what: &str, records: &[&[u8]]| {
        let laid_out: Vec<u8> = records.iter().flat_map(|r| super::frame(r).unwrap()).collect();
        assert_eq!(std::fs::read(&path).unwrap(), laid_out, "{what}");
        assert_eq!(read_journal(&path).unwrap(), records, "{what}");
        drop(Journal::open(&path, "test/journal").unwrap_or_else(|e| panic!("{what}: {e}")));
    };
    let fault = Arc::new(std::sync::atomic::AtomicBool::new(false));
    let j = Journal::open_with_fault(&path, "test/journal", Arc::clone(&fault)).unwrap();
    for r in ["one", "two", "three"] {
        j.append(r.into()).await.unwrap();
    }
    fault.store(true, std::sync::atomic::Ordering::SeqCst);
    j.append(b"lost".to_vec()).await.unwrap_err();
    let which = Arc::clone(j.which());
    drop(j);
    released(&path).await;
    let anew = |records: &[&[u8]]| Journal::open_anew(&path, "test/journal", &records.iter().map(|r| r.to_vec()).collect::<Vec<_>>(), Hooks::default(), &true.into(), &which).unwrap();
    drop(anew(&[b"three"]));
    released(&path).await;
    holds("anew after a failed append", &[b"three"]);
    released(&path).await;
    let j = anew(&[b"three"]);
    j.append(b"four".to_vec()).await.unwrap();
    assert!(matches!(j.rewrite(Box::new(|r: &[u8]| r != b"three")).await, Ok(RewriteOutcome::Done(_))));
    drop(j);
    released(&path).await;
    holds("a compaction", &[b"four"]);
    released(&path).await;
    drop(anew(&[b"four", b"five"]));
    released(&path).await;
    holds("anew after a compaction", &[b"four", b"five"]);
    released(&path).await;
    let _ = std::fs::remove_dir_all(&d);
}

/// **The consumer that carries v2.15.0's property.** An epoch floor recorded after a torn tail
/// survives a restart: `DurableEpochs::open` folds the journal and must find the record. On the
/// unrepaired code the fold meets a garbled frame and refuses to open at all.
#[tokio::test]
async fn an_epoch_recorded_after_a_torn_tail_survives_a_restart() {
    use crate::mandate::authority::DurableEpochs;
    let d = dir("epochs");
    let path = d.join("epochs.journal");
    // A torn tail with no complete record before it: the file a crash on the very first append leaves.
    std::fs::write(&path, &super::frame(b"{}").unwrap()[..6]).unwrap();

    {
        let e = DurableEpochs::open(&path).expect("a torn tail does not stop the node");
        e.record("cap/fleet", 2).await.expect("recorded");
        assert_eq!(e.floor("cap/fleet"), Some(2));
    }
    let reopened = DurableEpochs::open(&path).expect("the repaired journal opens");
    assert_eq!(reopened.floor("cap/fleet"), Some(2), "the floor recorded after the torn tail survives");
    let _ = std::fs::remove_dir_all(&d);
}

// ── R6 of `docs/plans/external-review-2026-10-31.md` (the review's F7) ─────────────────────────
//
// A fresh journal acknowledged its first record `OnDisk` after syncing the file's bytes and never
// the directory that names the file, so a power loss could keep the bytes and lose the name. The
// power-loss property itself is not observable without a filesystem fault adapter, which the
// journal does not go through (its syncs are `std::fs`, not the sim seam); what these pin is the
// order of the syncs, from a trace the journal reports, and that the sync runs on a real directory.

type Steps = std::sync::mpsc::Receiver<(&'static str, PathBuf)>;

/// The labels of the storage steps, in order.
fn steps(rx: &Steps) -> Vec<&'static str> {
    rx.try_iter().map(|(op, _)| op).collect()
}

/// **F7, the probe inverted.** On a fresh journal the directory holding the file is synced before
/// the first append is acknowledged. On the unrepaired code the trace is `["append.sync"]`.
#[tokio::test]
async fn a_fresh_journal_syncs_its_directory_before_the_first_append_is_acknowledged() {
    let d = dir("fresh-dir-sync");
    let path = d.join("evidence.log");
    let (tx, rx) = std::sync::mpsc::channel();
    let j = Journal::open_traced(&path, "test/journal", tx).expect("open");
    j.append(b"first".to_vec()).await.expect("appended");
    let trace = steps(&rx);
    let parent = trace.iter().position(|o| *o == "parent.sync");
    let append = trace.iter().position(|o| *o == "append.sync");
    assert!(
        matches!((parent, append), (Some(p), Some(a)) if p < a),
        "the directory entry must be synced before the first append is acknowledged: {trace:?}"
    );
    let _ = std::fs::remove_dir_all(&d);
}

/// A journal whose directories do not exist yet: every directory on the path has its entry synced
/// in the one above it, before the file's directory and the first append. On the unrepaired code
/// `create_dir_all` makes them and nothing syncs any.
#[tokio::test]
async fn a_journal_in_new_directories_syncs_each_one_it_created() {
    let d = dir("fresh-tree");
    let path = d.join("a").join("b").join("evidence.log");
    let (tx, rx) = std::sync::mpsc::channel();
    let j = Journal::open_traced(&path, "test/journal", tx).expect("open");
    j.append(b"first".to_vec()).await.expect("appended");
    let trace = steps(&rx);
    let dirs = trace.iter().filter(|o| **o == "dir.sync").count();
    assert!(dirs >= 3, "the temp dir, `a` and `b` at least: {trace:?}");
    assert_eq!(&trace[dirs..], ["file.sync", "parent.sync", "append.sync"], "every directory first: {trace:?}");
    let _ = std::fs::remove_dir_all(&d);
}

/// #718's review, findings 2 and 4: directories that exist but were never synced — an earlier
/// open's sync failed, or a concurrent opener created them and has not synced yet — are synced
/// in their holders on this open too. On the code before the fix nothing reports `dir.sync`.
#[tokio::test]
async fn a_journal_in_existing_unsynced_directories_syncs_their_holders() {
    let d = dir("existing-tree");
    let parent = d.join("a").join("b");
    std::fs::create_dir_all(&parent).unwrap(); // created, never synced
    let (tx, rx) = std::sync::mpsc::channel::<(&'static str, PathBuf)>();
    let _j = Journal::open_traced(parent.join("evidence.log"), "test/journal", tx).expect("open");
    let trace: Vec<_> = rx.try_iter().collect();
    let under: Vec<&PathBuf> =
        trace.iter().filter(|(op, p)| *op == "dir.sync" && p.starts_with(&d)).map(|(_, p)| p).collect();
    assert_eq!(under, [&d, &d.join("a")], "`a`'s entry in the temp dir, `b`'s in `a`: {trace:?}");
    assert_eq!(trace.last(), Some(&("parent.sync", parent.clone())), "then the file's entry in `b`");
    let _ = std::fs::remove_dir_all(&d);
}

/// Reopening an existing journal syncs its directories again — cheap, and it also covers a file an
/// earlier version created without the sync, on a machine that has not lost power since.
#[tokio::test]
async fn reopening_a_journal_syncs_its_directory_and_creates_none() {
    let d = dir("reopen-dir-sync");
    let path = d.join("evidence.log");
    {
        let j = Journal::open(&path, "test/journal").expect("open");
        j.append(b"first".to_vec()).await.expect("appended");
    }
    let (tx, rx) = std::sync::mpsc::channel();
    let _j = Journal::open_traced(&path, "test/journal", tx).expect("reopen");
    let trace = steps(&rx);
    assert_eq!(trace.last(), Some(&"parent.sync"), "{trace:?}");
    assert!(trace[..trace.len() - 2].iter().all(|o| *o == "dir.sync") && trace.len() > 2 && trace[trace.len() - 2] == "file.sync", "{trace:?}");
    let _ = std::fs::remove_dir_all(&d);
}

// ── Compaction (identity-and-lifecycle I2; the maintainer's decision of 2026-11-17) ─────────────

fn keep_all_but(drop: &'static [u8]) -> KeepRecord {
    Box::new(move |r: &[u8]| r != drop)
}

/// **A rewrite keeps the records chosen, in order, and the journal goes on appending to the new file.** Three records,
/// the middle one left out; a record appended after the rewrite is read back behind the two kept, at the sequence a
/// restart would give it. Seen failing first with the writer left on the handle it had (no reopen after the rename):
/// the later append was acknowledged `OnDisk` into the replaced file, and no reader returned it.
#[tokio::test]
async fn a_rewrite_keeps_the_chosen_records_and_later_appends_land_in_the_new_file() {
    let path = dir("rewrite").join("j.log");
    let j = Journal::open(&path, "test/rewrite").unwrap();
    for r in [&b"one"[..], b"two", b"three"] {
        j.append(r.to_vec()).await.unwrap();
    }
    assert_eq!(j.rewrite(keep_all_but(b"two")).await.unwrap(), RewriteOutcome::Done(Rewritten { kept: 2, dropped: 1 }));
    assert_eq!(read_journal(&path).unwrap(), vec![b"one".to_vec(), b"three".to_vec()]);
    let later = j.append(b"four".to_vec()).await.unwrap();
    assert_eq!(later.seq, 2, "numbered as a restart over the compacted file would number it");
    assert_eq!(read_journal(&path).unwrap(), vec![b"one".to_vec(), b"three".to_vec(), b"four".to_vec()]);
    // Nothing to drop: the file is not touched.
    let before = std::fs::metadata(&path).unwrap().modified().unwrap();
    assert_eq!(j.rewrite(Box::new(|_| true)).await.unwrap(), RewriteOutcome::Done(Rewritten { kept: 3, dropped: 0 }));
    assert_eq!(std::fs::metadata(&path).unwrap().modified().unwrap(), before);
    drop(j);
    tokio::time::sleep(std::time::Duration::from_millis(50)).await;
    let j = Journal::open(&path, "test/rewrite").unwrap();
    assert_eq!(j.append(b"five".to_vec()).await.unwrap().seq, 3);
}

/// **The compaction's storage order, witnessed: the new file is synced, then renamed over the journal, then the
/// directory is synced** — the order the persistence invariants require (a name is never durable before its bytes,
/// and the rename is made durable). Read from the trace the journal reports as each step returns. Seen failing first
/// with the temporary's `sync_all` removed (no `compact.sync` before the rename) and, in a second build, with the
/// directory sync after the rename removed (no `parent.sync` after it).
#[tokio::test]
async fn a_compaction_syncs_the_new_file_renames_it_and_syncs_the_directory() {
    let path = dir("rewrite-order").join("j.log");
    let (tx, rx) = std::sync::mpsc::channel();
    let j = Journal::open_traced(&path, "test/rewrite-order", tx).unwrap();
    for r in [&b"one"[..], b"two"] {
        j.append(r.to_vec()).await.unwrap();
    }
    while rx.try_recv().is_ok() {}
    j.rewrite(keep_all_but(b"one")).await.unwrap();
    let steps: Vec<&'static str> = rx.try_iter().map(|(op, _)| op).collect();
    assert_eq!(steps, vec!["compact.sync", "compact.rename", "parent.sync"], "the compaction's steps, in order");
}

/// **A compaction that stopped before its rename left a temporary; the next open removes it and reads the journal as
/// it was.** Seen failing first with the removal taken out of `open`: the temporary was still there.
#[tokio::test]
async fn an_open_removes_the_temporary_of_a_compaction_that_stopped_before_its_rename() {
    let path = dir("rewrite-stale").join("j.log");
    let crash = Arc::new(std::sync::atomic::AtomicU8::new(1));
    let j = Journal::open_with_crash(&path, "test/rewrite-stale", crash, None).unwrap();
    for r in [&b"one"[..], b"two"] {
        j.append(r.to_vec()).await.unwrap();
    }
    assert!(matches!(j.rewrite(keep_all_but(b"one")).await, Err(JournalError::Failed(_))));
    let tmp = PathBuf::from(format!("{}.compact", path.display()));
    assert!(tmp.exists());
    drop(j);
    tokio::time::sleep(std::time::Duration::from_millis(50)).await;
    let _j = Journal::open(&path, "test/rewrite-stale").unwrap();
    assert!(!tmp.exists(), "removed at open");
    assert_eq!(read_journal(&path).unwrap(), vec![b"one".to_vec(), b"two".to_vec()], "the journal as it was");
}

/// **A rewrite that fails before its rename says the journal is unchanged, and the writer goes on.** The temporary's
/// name is taken by a directory, so the new file cannot be written: the answer is `Unchanged`, the journal holds what
/// it held, the next append lands in it, and a rewrite once the name is free succeeds. Seen failing first with a
/// failure before the rename poisoning the writer: the append after it was refused.
#[tokio::test]
async fn a_rewrite_that_fails_before_its_rename_leaves_the_journal_and_its_writer_as_they_were() {
    let path = dir("rewrite-unchanged").join("j.log");
    let j = Journal::open(&path, "test/rewrite-unchanged").unwrap();
    for r in [&b"one"[..], b"two"] {
        j.append(r.to_vec()).await.unwrap();
    }
    let tmp = PathBuf::from(format!("{}.compact", path.display()));
    std::fs::create_dir(&tmp).unwrap();
    assert!(matches!(j.rewrite(keep_all_but(b"one")).await, Ok(RewriteOutcome::Unchanged(_))));
    assert_eq!(read_journal(&path).unwrap(), vec![b"one".to_vec(), b"two".to_vec()]);
    j.append(b"three".to_vec()).await.expect("the writer goes on");
    std::fs::remove_dir(&tmp).unwrap();
    assert_eq!(j.rewrite(keep_all_but(b"one")).await.unwrap(), RewriteOutcome::Done(Rewritten { kept: 2, dropped: 1 }));
    assert_eq!(read_journal(&path).unwrap(), vec![b"two".to_vec(), b"three".to_vec()]);
}

/// **A slow disk does not take the runtime with it** (#1160): while a sync waits, the runtime's one worker still runs
/// the node's other tasks, and the append is not answered. On the worker, the sync stopped everything on it, the
/// caller's own timer included.
#[tokio::test]
async fn a_sync_that_waits_leaves_the_worker_free_and_the_append_unanswered() {
    use std::sync::atomic::Ordering::SeqCst;
    let d = dir("held");
    let path = d.join("evidence.log");
    let hold = Arc::new(HeldSync::new(HELD));
    let j = Journal::open_with_held_sync(&path, "test/held", Arc::clone(&hold)).unwrap();
    let append = tokio::spawn({ let j = Arc::clone(&j); async move { j.append(b"permit".to_vec()).await } });
    // This task and the append share the one worker: it gets here with the sync still held only if the sync is elsewhere.
    let deadline = std::time::Instant::now() + std::time::Duration::from_secs(5);
    while hold.load(SeqCst) != REACHED {
        assert!(std::time::Instant::now() < deadline, "the sync held the runtime's worker");
        tokio::time::sleep(std::time::Duration::from_millis(1)).await;
    }
    assert!(!append.is_finished(), "answered before its record was synced");
    hold.store(0, SeqCst);
    assert_eq!(append.await.unwrap().expect("synced").durability, LocalDurability::OnDisk);
    let _ = std::fs::remove_dir_all(&d);
}

/// **A journal whose last write is still at the disk stays owned** when its handle goes: a second owner would scan and
/// truncate a file the first is still writing. It is free once that write is done.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_write_still_at_the_disk_keeps_the_journal_owned_after_its_handle_is_gone() {
    use std::sync::atomic::Ordering::SeqCst;
    let d = dir("held");
    let path = d.join("evidence.log");
    let hold = Arc::new(HeldSync::new(HELD));
    let j = Journal::open_with_held_sync(&path, "test/owned", Arc::clone(&hold)).unwrap();
    let append = tokio::spawn({ let j = Arc::clone(&j); async move { j.append(b"late".to_vec()).await } });
    let deadline = std::time::Instant::now() + std::time::Duration::from_secs(5);
    while hold.load(SeqCst) != REACHED {
        assert!(std::time::Instant::now() < deadline, "the append never reached its sync");
        tokio::time::sleep(std::time::Duration::from_millis(1)).await;
    }
    // The caller gives up and the handle goes, as at a shutdown past its bound.
    append.abort();
    let _ = append.await;
    drop(j);
    let refused = Journal::open(&path, "test/second").err().map(|e| e.kind());
    assert_eq!(refused, Some(std::io::ErrorKind::WouldBlock), "a second owner while the first still writes");
    hold.store(0, SeqCst);
    let deadline = std::time::Instant::now() + std::time::Duration::from_secs(5);
    let again = loop {
        match Journal::open(&path, "test/second") {
            Ok(j) => break j,
            Err(e) => assert!(std::time::Instant::now() < deadline, "never released: {e}"),
        }
        tokio::time::sleep(std::time::Duration::from_millis(1)).await;
    };
    assert_eq!(again.append(b"next".to_vec()).await.expect("appended").seq, 1, "the late record is on the file");
    let _ = std::fs::remove_dir_all(&d);
}

/// **An append that waits long is counted, answered or not** (#1160): one held past the threshold and then
/// acknowledged is slow; one never acknowledged ran out at [`ACK_TIMEOUT`] (two workers: a test build waits longer on one).
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_slow_append_and_a_lost_one_are_counted_apart() {
    let d = dir("slow");
    let path = d.join("evidence.log");
    let hold = Arc::new(HeldSync::new(HELD));
    let j = Journal::open_with_held_sync(&path, "test/slow", Arc::clone(&hold)).unwrap();
    let counted = || (j.waits().slow(LocalWait::JournalAppend), j.waits().timed_out(LocalWait::JournalAppend));
    let started = std::time::Instant::now();
    let append = tokio::spawn({ let j = Arc::clone(&j); async move { j.append(b"slow".to_vec()).await } });
    // The planted delay is the subject: just past the threshold, by the clock that measures it.
    while started.elapsed() < mycelium_core::local_wait::SLOW_WAIT + std::time::Duration::from_millis(200) {
        tokio::time::sleep(std::time::Duration::from_millis(20)).await;
    }
    hold.store(0, std::sync::atomic::Ordering::SeqCst);
    append.await.unwrap().expect("acknowledged");
    assert_eq!(counted(), (1, 0), "a slow append that was answered");
    j.append(b"prompt".to_vec()).await.expect("acknowledged");
    let slow = counted().0;
    // The disk stops answering for good, as far as this caller can tell.
    hold.store(HELD, std::sync::atomic::Ordering::SeqCst);
    assert_eq!(j.append(b"lost".to_vec()).await, Err(JournalError::DeliveryUnknown));
    assert_eq!(counted(), (slow, 1), "one that ran out is not also a slow one");
    assert_eq!(j.waits().unlogged(LocalWait::JournalAppend), slow - 1, "each kind's first line was logged");
    hold.store(0, std::sync::atomic::Ordering::SeqCst);
    let _ = std::fs::remove_dir_all(&d);
}

/// **A shutdown waits for a journal's last write, inside its bound** (#1069's wait, with the write on another thread): no
/// handle is left and the write is still at the disk, so the file is not yet anyone else's to open.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_shutdown_waits_for_the_write_and_not_only_for_the_handles() {
    use std::sync::atomic::Ordering::SeqCst;
    let d = dir("released");
    let hold = Arc::new(HeldSync::new(HELD));
    let j = Journal::open_with_held_sync(d.join("evidence.log"), "test/released", Arc::clone(&hold)).unwrap();
    let append = tokio::spawn({ let j = Arc::clone(&j); async move { j.append(b"last".to_vec()).await } });
    let deadline = std::time::Instant::now() + std::time::Duration::from_secs(5);
    while hold.load(SeqCst) != REACHED {
        assert!(std::time::Instant::now() < deadline, "the append never reached its sync");
        tokio::time::sleep(std::time::Duration::from_millis(1)).await;
    }
    append.abort();
    let _ = append.await;
    // `j` is the last handle, so only the write at the disk is left to wait for.
    let released = |j| crate::agent::lifecycle::released_within(None, vec![j], Vec::new(), "test/released", std::time::Duration::from_millis(50));
    assert!(!released(j).await, "released with a write at the disk");
    hold.store(0, SeqCst);
    // The write done and its share let go, a journal on the same file opens, and an idle one is released at once.
    let deadline = std::time::Instant::now() + std::time::Duration::from_secs(5);
    let idle = loop {
        match Journal::open(d.join("evidence.log"), "test/released") {
            Ok(j) => break j,
            Err(e) => assert!(std::time::Instant::now() < deadline, "never released: {e}"),
        }
        tokio::time::sleep(std::time::Duration::from_millis(1)).await;
    };
    assert!(released(idle).await, "an idle journal holds nothing");
    let _ = std::fs::remove_dir_all(&d);
}

/// **A slow append says what held it** (#1160): a sync the disk does not answer is the disk's; a writer that finds no
/// thread to run on is this process's, though the append waited as long. The one blocking thread is what stands in for a
/// process with none to spare.
#[test]
fn a_slow_append_tells_the_disk_from_a_process_with_no_thread_for_it() {
    use std::sync::atomic::Ordering::SeqCst;
    const PAST: std::time::Duration = std::time::Duration::from_millis(1_300);
    let d = dir("held-by");
    let rt = tokio::runtime::Builder::new_multi_thread().worker_threads(2).max_blocking_threads(1).enable_all().build().unwrap();
    rt.block_on(async {
        let hold = Arc::new(HeldSync::new(0));
        let j = Journal::open_with_held_sync(d.join("evidence.log"), "test/held-by", Arc::clone(&hold)).unwrap();
        j.set_ack_timeout_ms(60_000); // until the case that runs out
        j.append(b"prompt".to_vec()).await.expect("acknowledged");
        let before = (j.waits().slow(LocalWait::JournalAppend), j.waits_not_the_disk());

        // The disk: held inside the sync.
        hold.store(HELD, SeqCst);
        let release = { let hold = Arc::clone(&hold); std::thread::spawn(move || { std::thread::sleep(PAST); hold.store(0, SeqCst); }) };
        j.append(b"slow disk".to_vec()).await.expect("acknowledged");
        release.join().unwrap();
        assert_eq!((j.waits().slow(LocalWait::JournalAppend), j.waits_not_the_disk()), (before.0 + 1, before.1), "the disk held it");

        // The process: the one blocking thread is taken, and the disk is prompt.
        let taken = tokio::task::spawn_blocking(|| std::thread::sleep(PAST));
        j.append(b"no thread".to_vec()).await.expect("acknowledged");
        taken.await.unwrap();
        assert_eq!((j.waits().slow(LocalWait::JournalAppend), j.waits_not_the_disk()), (before.0 + 2, before.1 + 1), "the disk did not hold it");

        // One that runs out is told apart the same way.
        j.set_ack_timeout_ms(60);
        hold.store(HELD, SeqCst);
        assert_eq!(j.append(b"lost".to_vec()).await, Err(JournalError::DeliveryUnknown));
        assert_eq!((j.waits().timed_out(LocalWait::JournalAppend), j.waits_not_the_disk()), (1, before.1 + 1), "the disk held it");
        hold.store(0, SeqCst);
    });
    let _ = std::fs::remove_dir_all(&d);
}

// ── What waits together is synced together ───────────────────────────────────────────────────────

/// What an append task answers.
type Answering = tokio::task::JoinHandle<Result<Appended, JournalError>>;

/// A journal whose first append is at the disk and held there, with what a group is made of: everything handed over now waits
/// behind that sync, in the order it was handed over.
struct Held {
    j: Arc<Journal>,
    hold: Arc<HeldSync>,
    fault: Arc<std::sync::atomic::AtomicBool>,
    steps: Steps,
    first: Answering,
    d: PathBuf,
}

async fn until(what: &str, holds: impl Fn() -> bool) {
    let deadline = std::time::Instant::now() + std::time::Duration::from_secs(10);
    while !holds() {
        assert!(std::time::Instant::now() < deadline, "never: {what}");
        tokio::time::sleep(std::time::Duration::from_millis(1)).await;
    }
}

impl Held {
    async fn new(tag: &str) -> Self {
        Self::with(tag, Hooks::default()).await
    }

    async fn with(tag: &str, hooks: Hooks) -> Self {
        let d = dir(tag);
        let (trace, steps) = std::sync::mpsc::channel();
        let (hold, fault) = (Arc::new(HeldSync::new(HELD)), Arc::<std::sync::atomic::AtomicBool>::default());
        let hooks = Hooks { trace: Some(trace), hold: Some(Arc::clone(&hold)), fault: Some(Arc::clone(&fault)), ..hooks };
        let j = Journal::open_inner(&d.join("group.journal"), "test/group", hooks).unwrap();
        let first = tokio::spawn({ let j = Arc::clone(&j); async move { j.append(b"first".to_vec()).await } });
        until("the first append reaches its sync", || hold.load(std::sync::atomic::Ordering::SeqCst) == REACHED).await;
        let held = Self { j, hold, fault, steps, first, d };
        held.syncs();
        held
    }

    /// How many messages wait for the writer.
    fn waiting(&self) -> usize {
        QUEUE_DEPTH - self.j.tx.capacity()
    }

    /// Hand over one append; it waits in the queue when this returns.
    async fn append(&self, bytes: impl Into<Vec<u8>>) -> Answering {
        let (before, bytes) = (self.waiting(), bytes.into());
        let task = tokio::spawn({ let j = Arc::clone(&self.j); async move { j.append(bytes).await } });
        until("the append is handed over", || self.waiting() == before + 1).await;
        task
    }

    fn let_go(&self) {
        self.hold.store(0, std::sync::atomic::Ordering::SeqCst);
    }

    /// The syncs of appends since the last look.
    fn syncs(&self) -> usize {
        steps(&self.steps).into_iter().filter(|s| *s == "append.sync").count()
    }

    /// The records on the file, once its writer is done with it.
    async fn read_back(self) -> Vec<String> {
        let path = self.j.path().to_path_buf();
        until("the writer is done", || !self.j.writing()).await;
        drop(self.j);
        // Through an open, which repairs the file as a restart does.
        let _again = Journal::open(&path, "test/again").expect("reopens");
        let records = read_journal(&path).unwrap().into_iter().map(|r| String::from_utf8_lossy(&r).into_owned()).collect();
        let _ = std::fs::remove_dir_all(&self.d);
        records
    }
}

/// **What waits behind a sync shares the next one, and each is answered only after it.** Five appends wait behind one that is at
/// the disk. None is answered while its own sync is held; one sync serves the five, and each has the number its place gives it.
///
/// Seen failing first: five syncs.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn appends_that_wait_together_are_synced_together_and_answered_after_it() {
    let held = Held::new("group").await;
    let mut group = Vec::new();
    for n in 0..5 {
        group.push(held.append(format!("record {n}")).await);
    }
    held.let_go();
    let mut numbered = Vec::new();
    for a in group {
        numbered.push(a.await.unwrap().map(|a| (a.seq, a.durability)));
    }
    assert_eq!(numbered, (1..=5).map(|seq| Ok((seq, LocalDurability::OnDisk))).collect::<Vec<_>>());
    assert_eq!(held.syncs(), 2, "the first append's, and one for the five behind it");

    assert_eq!(held.read_back().await.len(), 6);
}

/// **The frames that a journal writes together say that they are one group**, so a hole that a power loss leaves in the first of them is cut with the rest. Found by a planted
/// fault: with the field left at 0 each test still passed, for they laid their groups out themselves, and such a hole would have refused the start.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_hole_in_a_group_as_the_journal_wrote_it_is_cut() {
    let held = Held::new("group-hole").await;
    let (path, d) = (held.j.path().to_path_buf(), held.d.clone());
    let alone = std::fs::metadata(&path).unwrap().len() as usize;
    let group = [held.append(vec![b'a'; 1_500]).await, held.append(vec![b'b'; 1_500]).await];
    held.let_go();
    for a in group {
        a.await.unwrap().unwrap();
    }
    assert_eq!(held.syncs(), 2, "the two were one group");
    let whole = std::fs::read(&path).unwrap();
    assert_eq!(held.read_back().await.len(), 3);
    let (holed, mut file) = (d.join("holed.journal"), whole);
    let sector = mycelium_core::frames::SECTOR as usize;
    let hole = alone.next_multiple_of(sector);
    file[hole..hole + sector].fill(0);
    std::fs::create_dir_all(&d).unwrap();
    std::fs::write(&holed, &file).unwrap();
    let kept = Journal::open(&holed, "test/holed").map(|j| j.truncated_at_open);
    let _ = std::fs::remove_dir_all(&d);
    assert_eq!(kept.unwrap(), Some(Cut { at: alone as u64, bytes: (file.len() - alone) as u64, records: 1 }));
}

/// **A group is answered after its own sync, not after the one before.** With the group's sync held, none of it is answered.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn no_append_of_a_group_is_answered_before_the_groups_sync() {
    use std::sync::atomic::Ordering::SeqCst;
    let held = Held::new("group-held").await;
    let group = [held.append(b"a".to_vec()).await, held.append(b"b".to_vec()).await, held.append(b"c".to_vec()).await];
    // One sync goes through and the next is held: the gate is set again while the first append's answer is on its way.
    held.hold.store(ONE_THROUGH, SeqCst);
    until("the group reaches its sync", || held.hold.load(SeqCst) == REACHED).await;
    held.first.await.unwrap().expect("the first append is through");
    assert!(group.iter().all(|a| !a.is_finished()), "answered before its record was synced");
    held.hold.store(0, SeqCst);
    for a in group {
        assert_eq!(a.await.unwrap().expect("synced").durability, LocalDurability::OnDisk);
    }
    let _ = std::fs::remove_dir_all(&held.d);
}

/// **One failed write fails every append of its group and poisons the journal**, as it did one: none of them is known to be on
/// disk. The record acknowledged before is there after a restart, and the journal takes appends again.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_failed_write_fails_its_whole_group_and_poisons_the_journal() {
    let held = Held::new("group-fails").await;
    let group = [held.append(b"a".to_vec()).await, held.append(b"b".to_vec()).await, held.append(b"c".to_vec()).await];
    held.fault.store(true, std::sync::atomic::Ordering::SeqCst);
    held.let_go();
    for a in group {
        let e = a.await.unwrap().expect_err("a member of the failed group was acknowledged");
        assert!(matches!(&e, JournalError::Failed(why) if why.contains("injected")), "{e:?}");
    }
    let after = held.j.append(b"after".to_vec()).await.expect_err("the journal is poisoned");
    assert!(after.to_string().contains("poisoned"), "{after}");
    assert_eq!(held.syncs(), 1, "the first append's alone");
    assert_eq!(held.read_back().await, ["first"]);
}

/// **A rewrite ends a group**: it sees the appends handed over before it, already answered for, and none behind it, whose records go
/// to the new file.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_rewrite_between_two_appends_sees_the_one_before_it_and_not_the_one_behind() {
    let held = Held::new("group-rewrite").await;
    let before = [held.append(b"drop".to_vec()).await, held.append(b"keep".to_vec()).await];
    let seen = Arc::new(std::sync::Mutex::new(Vec::new()));
    let rewrite = tokio::spawn({
        let (j, seen) = (Arc::clone(&held.j), Arc::clone(&seen));
        async move { j.rewrite(Box::new(move |r| { seen.lock().unwrap().push(r.to_vec()); r != b"drop" && r != b"behind" })).await }
    });
    until("the rewrite is handed over", || held.waiting() == 3).await;
    let behind = held.append(b"behind".to_vec()).await;
    held.let_go();
    for b in before {
        b.await.unwrap().expect("appended");
    }
    assert_eq!(rewrite.await.unwrap(), Ok(RewriteOutcome::Done(Rewritten { kept: 2, dropped: 1 })));
    assert_eq!(*seen.lock().unwrap(), [b"first".to_vec(), b"drop".to_vec(), b"keep".to_vec()]);
    assert_eq!(behind.await.unwrap().expect("appended").seq, 2, "numbered behind what was kept");
    assert_eq!(held.read_back().await, ["first", "keep", "behind"]);
}

/// **A caller that is gone neither ends its group nor harms the journal**: its record is written with the others', which are
/// answered.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_caller_that_gave_up_does_not_hold_up_its_group() {
    let held = Held::new("group-gone").await;
    let (a, gone, c) = (held.append(b"a".to_vec()).await, held.append(b"gone".to_vec()).await, held.append(b"c".to_vec()).await);
    gone.abort();
    assert!(gone.await.is_err_and(|e| e.is_cancelled()));
    held.let_go();
    assert_eq!((a.await.unwrap().unwrap().seq, c.await.unwrap().unwrap().seq), (1, 3));
    held.j.append(b"next".to_vec()).await.expect("the journal is sound");
    assert_eq!(held.read_back().await, ["first", "a", "gone", "c", "next"]);
}

/// **A group is bounded**, by its records and by their bytes, so none waits behind an unbounded write.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_group_is_bounded_by_number_and_by_bytes() {
    let held = Held::new("group-bounds").await;
    let mut waiting = Vec::new();
    for n in 0..GROUP_RECORDS + 1 {
        waiting.push(held.append(format!("{n}")).await);
    }
    held.let_go();
    for w in waiting.drain(..) {
        w.await.unwrap().expect("appended");
    }
    assert_eq!(held.syncs(), 3, "the first, a full group, and the one left over");
    let _ = std::fs::remove_dir_all(&held.d);

    let held = Held::new("group-bytes").await;
    for _ in 0..4 {
        waiting.push(held.append(vec![b'x'; GROUP_BYTES / 2]).await);
    }
    held.let_go();
    for w in waiting {
        w.await.unwrap().expect("appended");
    }
    assert_eq!(held.syncs(), 3, "the first, and two groups of two");
    let _ = std::fs::remove_dir_all(&held.d);
}

/// **A record too large for a frame is refused alone**: the full group around it is written and answered, numbered as if it had not
/// been there, and the journal is sound.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn one_record_too_large_is_refused_alone_in_a_full_group() {
    let held = Held::with("group-large", Hooks { largest: Some(100), ..Hooks::default() }).await;
    let mut group = Vec::new();
    for n in 0..GROUP_RECORDS {
        group.push(held.append(if n == 100 { vec![b'x'; 101] } else { format!("{n}").into_bytes() }).await);
    }
    held.let_go();
    let mut answers = Vec::new();
    for a in group {
        answers.push(a.await.unwrap().map(|a| a.seq));
    }
    let refused = answers.remove(100).expect_err("a record no frame holds was acknowledged");
    assert_eq!(refused, JournalError::Failed("record too large".into()));
    assert_eq!(answers, (1..GROUP_RECORDS as u64).map(Ok).collect::<Vec<_>>());
    assert_eq!(held.syncs(), 2, "the first append's and the group's");
    held.j.append(b"next".to_vec()).await.expect("the journal is sound");
    let kept = held.read_back().await;
    assert_eq!((kept.len(), kept[100].as_str(), kept[101].as_str()), (GROUP_RECORDS + 1, "99", "101"));
}

/// **A group is answered in the order it came**, by the writer: each answer finds the next one not given yet. It is shown on
/// answers nobody waits for by a task, whose wake-up order is the runtime's.
#[test]
fn a_group_is_answered_in_the_order_it_came() {
    let d = dir("group-order");
    let (tx, rx) = std::sync::mpsc::channel();
    let file = std::fs::OpenOptions::new().create(true).append(true).open(d.join("group.journal")).unwrap();
    let mut writer = Writer {
        file, path: d.join("group.journal"), seq: 0, poisoned: None, disk: Arc::default(), which: Arc::default(), fault: None, stall: None, trace: None, crash: None, hold: None, sync_takes: None, largest: None,
    };
    let rt = tokio::runtime::Builder::new_current_thread().build().unwrap();
    let mut group = Vec::new();
    for n in 0..20u64 {
        let (ack, answer) = oneshot::channel::<Appending>();
        group.push(Msg::Append { bytes: vec![n as u8], ack, owner: None });
        let tx = tx.clone();
        // One thread, first in first out: the tasks run in the order their answers woke them.
        rt.spawn(async move { tx.send((n, answer.await.unwrap().unwrap().0)).unwrap(); });
    }
    rt.block_on(async {
        tokio::task::yield_now().await;
        writer.take(group);
        for _ in 0..20 {
            tokio::task::yield_now().await;
        }
    });
    assert_eq!(rx.try_iter().collect::<Vec<_>>(), (0..20).map(|n| (n, n)).collect::<Vec<_>>());
    let _ = std::fs::remove_dir_all(&d);
}

/// **A journal is not started anew while a group is still written** (#1088): the group holds the file until its write is done, also
/// when nobody has its handle any more. After that the new journal holds what it is given, and nothing of the group.
#[cfg(feature = "compliance")]
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_start_anew_waits_for_the_group_that_is_written() {
    use std::sync::atomic::Ordering::SeqCst;
    let held = Held::new("group-anew").await;
    let group = [held.append(b"a".to_vec()).await, held.append(b"b".to_vec()).await];
    held.hold.store(ONE_THROUGH, SeqCst);
    until("the group reaches its sync", || held.hold.load(SeqCst) == REACHED).await;
    held.first.await.unwrap().expect("the first append is through");
    for a in &group {
        a.abort();
    }
    let (path, hold, d) = (held.j.path().to_path_buf(), Arc::clone(&held.hold), held.d.clone());
    for a in group {
        let _ = a.await;
    }
    let which = Arc::clone(held.j.which());
    drop(held.j);
    let anew = || Journal::open_anew(&path, "test/anew", &[b"kept".to_vec()], Hooks::default(), &true.into(), &which);
    assert_eq!(anew().err().map(|e| e.kind()), Some(std::io::ErrorKind::WouldBlock), "started anew under a write");
    hold.store(0, SeqCst);
    let deadline = std::time::Instant::now() + std::time::Duration::from_secs(10);
    let j = loop {
        match anew() {
            Ok(j) => break j,
            Err(e) => assert!(std::time::Instant::now() < deadline, "never released: {e}"),
        }
        tokio::time::sleep(std::time::Duration::from_millis(1)).await;
    };
    assert_eq!(j.append(b"next".to_vec()).await.expect("appended").seq, 1);
    drop(j);
    assert_eq!(read_journal(&path).unwrap(), [b"kept".to_vec(), b"next".to_vec()]);
    let _ = std::fs::remove_dir_all(&d);
}

/// **What a group saves, measured**: 300-byte records from 1, 10 and 100 callers, each handing over its next when the last is
/// answered, with a sync for each record and with groups; on this machine's disk (`TMPDIR` says which), and with a wait of 20 ms in
/// the place of the sync. Printed: records a second, the wait of one append, and the syncs.
#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
#[ignore = "a measurement: cargo test --release --lib what_a_group_saves_is_measured -- --ignored --nocapture"]
async fn what_a_group_saves_is_measured() {
    let disks = [("this disk ", None), ("20 ms sync", Some(std::time::Duration::from_millis(20)))];
    for ((disk, sync_takes), callers) in disks.into_iter().flat_map(|d| [1usize, 10, 100].map(|c| (d, c))) {
        for alone in [true, false] {
            let d = dir("measured");
            let (trace, steps_of) = std::sync::mpsc::channel();
            let j = Journal::open_inner(&d.join("group.journal"), "test/measured", Hooks { trace: Some(trace), alone, sync_takes, ..Hooks::default() }).unwrap();
            steps(&steps_of);
            let each = (if sync_takes.is_some() { 200 } else { 600 }) / callers;
            let began = std::time::Instant::now();
            let tasks: Vec<_> = (0..callers).map(|_| {
                let j = Arc::clone(&j);
                tokio::spawn(async move {
                    let mut waits = Vec::with_capacity(each);
                    for _ in 0..each {
                        let at = std::time::Instant::now();
                        j.append(vec![b'x'; 300]).await.expect("appended");
                        waits.push(at.elapsed().as_secs_f64() * 1_000.0);
                    }
                    waits
                })
            }).collect();
            let mut waits = Vec::new();
            for t in tasks {
                waits.extend(t.await.unwrap());
            }
            let took = began.elapsed().as_secs_f64();
            waits.sort_by(f64::total_cmp);
            let at = |p: f64| waits[((waits.len() - 1) as f64 * p) as usize];
            println!(
                "{disk}, {callers:>3} callers, {}: {:>6.0} records/s; an append waits {:.2} / {:.2} / {:.2} ms (mean / p50 / p99); {} syncs for {} records",
                if alone { "a sync each" } else { "in groups  " }, waits.len() as f64 / took, waits.iter().sum::<f64>() / waits.len() as f64, at(0.5), at(0.99),
                steps(&steps_of).into_iter().filter(|s| *s == "append.sync").count(), waits.len(),
            );
            drop(j);
            let _ = std::fs::remove_dir_all(&d);
        }
    }
}

// ── What a crash leaves of a group ──────────────────────────────────────────────────────────────

/// Records laid out as one group.
fn group_of(records: &[Vec<u8>]) -> Vec<u8> {
    let mut group = Vec::new();
    for r in records {
        let before = group.len() as u32;
        group.extend(JOURNAL.frame_in_group(r, before).unwrap());
    }
    group
}

/// Three groups of four records, 1 500 bytes each, so that a sector can lie within one; where each group and each frame begins.
fn three_groups(middle: Vec<u8>) -> (Vec<u8>, Vec<usize>, Vec<usize>) {
    let (mut file, mut groups, mut frames) = (Vec::new(), Vec::new(), Vec::new());
    for g in 0..3u8 {
        groups.push(file.len());
        let records: Vec<Vec<u8>> = (0..4u8).map(|n| if n == 2 { middle.clone() } else { vec![b'a' + 4 * g + n; 1_500] }).collect();
        let group = group_of(&records);
        frames.extend(group.windows(JOURNAL.marker().len()).enumerate().filter(|(_, w)| *w == JOURNAL.marker()).map(|(at, _)| file.len() + at));
        file.extend(group);
    }
    assert_eq!(frames.len(), 12);
    (file, groups, frames)
}

/// Whether the journal opens over `file` and reads, and with how many records; a refused one is left as it was.
fn opened(path: &Path, file: &[u8]) -> Result<u64, String> {
    std::fs::write(path, file).unwrap();
    let read = read_journal(path).map(|r| r.len() as u64);
    match recover(path) {
        Ok(r) => match read {
            Ok(read) => {
                assert_eq!(read, r.records, "the reader says the same");
                Ok(read)
            }
            Err(e) => Err(e.to_string()),
        },
        Err(e) => {
            assert_eq!(std::fs::read(path).unwrap(), file);
            Err(e.to_string())
        }
    }
}

/// **A hole in the last group is what a power loss left of it, and is cut away; anywhere else, and anything but zeros, is damage.** A group is answered
/// after its sync, so of the last one nothing was promised; an earlier one had been synced, or the next would not have begun. The
/// hole is put at the group's first frame, over a header in its middle, inside one record, and from there to the end; then the
/// same in the group before; and one changed byte in place of each hole. A record that holds a whole frame of a group of
/// its own stands behind the hole, and is no later group.
#[tokio::test]
async fn a_hole_in_the_last_group_is_cut_and_any_other_damage_refused() {
    let d = dir("hole");
    std::fs::create_dir_all(&d).unwrap();
    let path = d.join("a.journal");
    let sector = mycelium_core::frames::SECTOR as usize;
    let forged = [vec![b'x'; 700], frame(b"a later group, says whoever wrote this").unwrap(), vec![b'x'; 700]].concat();
    for middle in [vec![b'm'; 1_500], forged] {
        let (file, groups, frames) = three_groups(middle);
        assert_eq!(opened(&path, &file), Ok(12));
        for g in [2, 1] {
            let last = g == 2;
            // Each hole begins where a group does or where a sector does.
            let inside = (frames[4 * g + 1] + HEADER).next_multiple_of(sector);
            let holes = [
                ("the first frame", groups[g]..groups[g].next_multiple_of(sector), 4 * g),
                ("a header", frames[4 * g + 1] / sector * sector..frames[4 * g + 1].next_multiple_of(sector), 4 * g),
                ("one record", inside..inside + sector, 4 * g + 1),
                ("to the end of the group", inside..groups.get(g + 1).copied().unwrap_or(file.len()), 4 * g + 1),
            ];
            for (what, hole, kept) in holes {
                assert!(!hole.is_empty(), "{what}");
                let mut holed = file.clone();
                holed[hole.clone()].fill(0);
                let said = opened(&path, &holed);
                if last {
                    assert_eq!(said, Ok(kept as u64), "{what}");
                } else {
                    // What no header shows is for whoever reads the record.
                    let read = read_journal(&path).expect_err(what).to_string();
                    assert!(read.contains("is not what was written"), "{what}: {read}");
                }
                let mut changed = file.clone();
                changed[hole.start + 3] ^= 0x04;
                std::fs::write(&path, &changed).unwrap();
                assert!(read_journal(&path).is_err() && (!last || recover(&path).is_err()), "{what}: a changed byte in group {g}");
            }
        }
    }
    let _ = std::fs::remove_dir_all(&d);
}

/// **What a power loss can leave of one record written alone**: its header and zeros for its body; its first 4 KiB and zeros; half of its header, or
/// the marker alone, and zeros; zeros, and then the data of its second page. Each is cut, and the record before it stays. With a later
/// record behind it each is damage, and so is each with a changed byte in place of the zeros.
#[tokio::test]
async fn what_a_crash_leaves_of_one_last_record_is_cut() {
    let d = dir("one-record");
    std::fs::create_dir_all(&d).unwrap();
    let path = d.join("a.journal");
    let before = frame(b"before").unwrap();
    let (after, at) = (frame(b"after").unwrap(), before.len());
    for size in [3usize, 700, 9_000] {
        let record: Vec<u8> = (0..size).map(|n| b'a' + (n % 23) as u8).collect();
        let whole = [&before[..], &frame(&record).unwrap()].concat();
        let mut left = vec![("the header, and zeros for the body", at + HEADER..whole.len()), ("half a header", at + HEADER / 2..whole.len()), ("the marker alone", at + JOURNAL.marker().len()..whole.len()), ("nothing but zeros", at..whole.len())];
        if size > 8_192 {
            left.extend([("the first 4 KiB", 4_096..whole.len()), ("the second page's data", at..4_096)]);
        }
        for (what, zeros) in left {
            let what = format!("{what} of {size} bytes");
            let mut file = whole.clone();
            file[zeros.clone()].fill(0);
            assert_eq!(opened(&path, &file), Ok(1), "{what}");
            assert!(opened(&path, &[&file[..], &after].concat()).is_err(), "{what}, and a later record");
            let mut changed = whole.clone();
            changed[zeros.start] ^= 0x04;
            assert!(opened(&path, &changed).is_err(), "a changed byte in place of: {what}");
        }
    }
    let _ = std::fs::remove_dir_all(&d);
}

/// **After the cut the journal goes on where the last acknowledged record ends**, however long the hole is; and a later group is found
/// however far behind it stands, and a header that lies across two pieces of the search.
#[tokio::test]
async fn a_journal_goes_on_behind_a_cut_however_long_the_hole() {
    let d = dir("cut");
    std::fs::create_dir_all(&d).unwrap();
    let path = d.join("a.journal");
    let (mut file, groups, _) = three_groups(vec![b'm'; 1_500]);
    let (sector, whole) = (groups[2].next_multiple_of(mycelium_core::frames::SECTOR as usize), file.len());
    file[groups[2]..sector].fill(0);
    std::fs::write(&path, &file).unwrap();
    let j = Journal::open(&path, "test/journal").unwrap();
    assert_eq!(j.truncated_at_open, Some(Cut { at: groups[2] as u64, bytes: (whole - groups[2]) as u64, records: 8 }));
    assert_eq!(j.append(b"next".to_vec()).await.unwrap().seq, 8);
    drop(j);
    assert_eq!(read_journal(&path).unwrap().last().unwrap(), b"next");
    let good = frame(b"one").unwrap();
    const MIB: usize = 1024 * 1024;
    for zeros in [17 * MIB, MIB - 10, 2 * MIB + 3] {
        let holed = [&good[..], &vec![0; zeros]].concat();
        assert_eq!(opened(&path, &holed), Ok(1), "{zeros} zeros");
        assert!(opened(&path, &[&holed[..], &good].concat()).is_err(), "{zeros} zeros, and a later group");
        // The rest of the same group: behind a record that never arrived, its own frames.
        let same = JOURNAL.frame_in_group(b"two", zeros as u32).unwrap();
        assert_eq!(opened(&path, &[&holed[..], &same].concat()), Ok(1), "{zeros} zeros, and the rest of the group");
    }
    let _ = std::fs::remove_dir_all(&d);
}

/// **What a start cut off a journal is told in the audit, once**: which journal, where, and how much. Seen failing first: only the log had it.
#[cfg(feature = "compliance")]
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn what_a_start_cut_off_a_journal_is_told_in_the_audit_once() {
    use crate::agent::call_mint_tests::{node, until, Opts};
    let port = crate::test_util::alloc_port();
    let opts = Opts { persist: true, gossip_port: Some(port), ..Opts::default() };
    let base = crate::agent::call_mint_tests::test_dir(&port.to_string());
    let _ = std::fs::remove_dir_all(&base);
    let uses = crate::agent::grant_journals::uses_path(&base.join("persist"), &crate::NodeId::new("127.0.0.1", port).unwrap());
    let evidence = base.join("evidence.log");
    let good = frame(br#"{"v":3,"e":"released","key":"k","use":"u","at_ms":1}"#).unwrap();
    for path in [&uses, &evidence] {
        std::fs::create_dir_all(path.parent().unwrap()).unwrap();
        std::fs::write(path, [&good[..], &[0; 700]].concat()).unwrap();
    }
    // And the KV's log: one entry, and two writes behind a hole that never reached the disk.
    let log = base.join("persist").join(format!("127.0.0.1:{port}")).join("kv").join("wal.bin");
    std::fs::create_dir_all(log.parent().unwrap()).unwrap();
    let mut file = std::fs::read(std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("tests/fixtures/persistence/kv-frames-1/wal.bin")).unwrap();
    let kept = file.len();
    file.extend([0; 700]);
    file.extend(mycelium_core::frames::LOG.frame_in_group(b"an entry", 700).unwrap());
    std::fs::write(&log, &file).unwrap();
    let mut told = Vec::new();
    for _ in 0..2 {
        let n = node(opts.clone()).await;
        let cuts = || n.a.audit_stream(n.a.node_id()).iter().filter_map(|r| r.record.target.strip_prefix(crate::JOURNAL_CUT_TARGET).map(|j| (j.to_string(), r.record.detail.clone().unwrap()))).collect::<Vec<_>>();
        until(|| cuts().len() >= 3, std::time::Duration::from_secs(10)).await;
        told.push(cuts());
        n.a.shutdown().await;
        let old = Arc::downgrade(&n.a.task_ctx);
        drop(n);
        assert!(crate::agent::call_mint_tests::released(old).await);
    }
    let _ = std::fs::remove_dir_all(&base);
    let mut first = told[0].clone();
    first.sort();
    assert_eq!(first.iter().map(|(j, _)| j.as_str()).collect::<Vec<_>>(), ["ae/journal", "grant/uses", "kv/wal"]);
    let (_, of_log) = first.pop().unwrap();
    assert!(of_log.contains(&format!(r#""at_byte":{kept}"#)) && of_log.contains(r#""records_kept":5"#) && of_log.contains(r#""whole_entries_cut":1"#), "{of_log}");
    assert!(first.iter().all(|(_, d)| d.contains(r#""bytes_cut":700"#) && d.contains(r#""records_kept":1"#)), "{first:?}");
    assert_eq!(told[1].len(), 3, "not again at the next start");
}

/// **What a start sets aside of the KV is told in the audit**: the files, where they went, and why. Seen failing first: only the log said so.
#[cfg(feature = "compliance")]
#[tokio::test]
async fn a_kv_file_set_aside_is_told_in_the_audit() {
    use crate::agent::call_mint_tests::until;
    let port = crate::test_util::alloc_port();
    let d = dir(&format!("set-aside-{port}"));
    let id = crate::NodeId::new("127.0.0.1", port).unwrap();
    let kv = d.join(id.to_string()).join("kv");
    std::fs::create_dir_all(&kv).unwrap();
    std::fs::write(kv.join("snapshot.bin"), crate::test_util::damaged_snapshot()).unwrap();
    let mut cfg = crate::GossipConfig::default();
    cfg.bind_port = port;
    let mut persistence = crate::PersistenceConfig::new(d.clone());
    persistence.on_unreadable = crate::config::OnUnreadable::Quarantine;
    cfg.persistence = Some(persistence);
    let mut tls = crate::TlsConfig::default();
    tls.auto_cert_dir = d.join("certs");
    cfg.tls = Some(tls);
    let a = crate::GossipAgent::new(id.clone(), cfg);
    a.start().await.unwrap();
    let told = || a.audit_stream(&id).iter().find(|r| r.record.target == crate::KV_SET_ASIDE_TARGET).and_then(|r| r.record.detail.clone());
    until(|| told().is_some(), std::time::Duration::from_secs(10)).await;
    let detail = told();
    a.shutdown().await;
    let _ = std::fs::remove_dir_all(&d);
    let detail = detail.expect("a record");
    assert!(detail.contains("snapshot.bin is corrupt") && detail.contains("snapshot.bin.unreadable-1"), "{detail}");
}

/// **An open syncs the file it takes over before anything is written behind it**: a process killed between its write and its sync leaves a group
/// that only the system's memory has. Shown by the order of the steps, since no power is lost here. Seen failing first: no sync.
#[tokio::test]
async fn an_open_syncs_what_it_takes_over_before_the_first_append() {
    let d = dir("open-sync");
    std::fs::create_dir_all(&d).unwrap();
    let path = d.join("a.journal");
    for left in [group_of(&[b"written".to_vec(), b"never answered".to_vec()]), [frame(b"good").unwrap(), vec![0; 600]].concat()] {
        std::fs::write(&path, &left).unwrap();
        let (tx, rx) = std::sync::mpsc::channel();
        let j = Journal::open_traced(&path, "test/journal", tx).unwrap();
        j.append(b"next".to_vec()).await.unwrap();
        let steps: Vec<_> = rx.try_iter().map(|(op, _)| op).filter(|op| *op != "dir.sync").collect();
        assert_eq!(steps, ["file.sync", "parent.sync", "append.sync"]);
    }
    let _ = std::fs::remove_dir_all(&d);
}

/// **A journal is its owner's alone to read**: one that is made, one left readable by an earlier release, what a compaction puts in its place, and
/// one started anew. Seen failing first: 0644, each.
#[cfg(all(unix, feature = "compliance"))]
#[tokio::test]
async fn a_journal_is_its_owners_alone_to_read() {
    use std::os::unix::fs::PermissionsExt as _;
    let d = dir("modes");
    let path = d.join("a.journal");
    let mode = || std::fs::metadata(&path).unwrap().permissions().mode() & 0o777;
    let mut modes = Vec::new();
    let j = Journal::open(&path, "test/journal").unwrap();
    for r in ["one", "two"] {
        j.append(r.into()).await.unwrap();
    }
    modes.push(mode());
    j.rewrite(Box::new(|r: &[u8]| r != b"one")).await.unwrap();
    modes.push(mode());
    drop(j);
    std::fs::set_permissions(&path, std::fs::Permissions::from_mode(0o644)).unwrap();
    let j = Journal::open(&path, "test/journal").unwrap();
    modes.push(mode());
    let which = Arc::clone(j.which());
    drop(j);
    drop(Journal::open_anew(&path, "test/journal", &[b"kept".to_vec()], Hooks::default(), &true.into(), &which).unwrap());
    modes.push(mode());
    let _ = std::fs::remove_dir_all(&d);
    assert_eq!(modes, [0o600; 4]);
}

/// **Everything a node keeps is its user's alone to read**, the log and the snapshot of its KV and the lock files as well as the journals:
/// what it makes, and what an earlier release left open. Not the directory the operator made for it. Every file there is, by walking
/// them. Seen failing first: 0644 for the log, the snapshot and each lock file, 0755 for each directory.
#[cfg(all(unix, feature = "compliance"))]
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn everything_a_node_keeps_is_its_users_alone_to_read() {
    use std::os::unix::fs::PermissionsExt as _;
    fn walk(dir: &std::path::Path, seen: &mut Vec<(PathBuf, u32)>) {
        for e in std::fs::read_dir(dir).unwrap().flatten() {
            seen.push((e.path(), e.metadata().unwrap().permissions().mode() & 0o777));
            if e.path().is_dir() {
                walk(&e.path(), seen);
            }
        }
    }
    let set = |path: &std::path::Path, mode| std::fs::set_permissions(path, std::fs::Permissions::from_mode(mode)).unwrap();
    let port = crate::test_util::alloc_port();
    let d = dir(&format!("owner-{port}"));
    std::fs::create_dir_all(&d).unwrap();
    set(&d, 0o755);
    let mut cfg = crate::GossipConfig::default();
    cfg.bind_port = port;
    cfg.persistence = Some(crate::PersistenceConfig::new(d.join("state")));
    let mut tls = crate::TlsConfig::default();
    tls.auto_cert_dir = d.join("state").join("certs"); // as a deployment with one volume keeps them
    cfg.tls = Some(tls);
    let mut found = Vec::new();
    for _ in 0..2 {
        let a = crate::GossipAgent::new(crate::NodeId::new("127.0.0.1", port).unwrap(), cfg.clone());
        a.start().await.unwrap();
        assert!(a.kv().set_async("k", bytes::Bytes::from_static(b"v")).await);
        a.shutdown().await;
        drop(a);
        let mut seen = Vec::new();
        walk(&d.join("state"), &mut seen);
        // Every file, and the directories of the node's own; the others are left to the umask.
        let own = d.join("state").join(format!("127.0.0.1:{port}"));
        seen.retain(|(p, _)| p.is_file() || p.starts_with(&own));
        assert!(seen.iter().any(|(p, _)| *p == own));
        found.push(seen.clone());
        // As an earlier release left them.
        for (path, _) in seen.iter().filter(|(p, _)| p.starts_with(d.join("state").join(format!("127.0.0.1:{port}")))) {
            set(path, if path.is_dir() { 0o755 } else { 0o644 });
        }
    }
    let above = std::fs::metadata(&d).unwrap().permissions().mode() & 0o777;
    let _ = std::fs::remove_dir_all(&d);
    assert_eq!(above, 0o755, "the operator's");
    for seen in &found {
        for name in ["wal.bin", "snapshot.bin", "wal.bin.lock"] {
            assert!(seen.iter().any(|(p, _)| p.ends_with(name)), "{name}: {seen:?}");
        }
        // The fleet's certificate is for everybody: a partner is handed it.
        let open: Vec<_> = seen.iter().filter(|(p, mode)| mode & 0o077 != 0 && p.extension().is_none_or(|e| e != "pem" && e != "crt")).collect();
        assert!(open.is_empty(), "{open:?}");
    }
}

/// **A journal closed under a handle that is kept writes what it was given, and only then is its file free.** The record is at the
/// disk when the journal is closed: it stays owned until that write is done, and the record is there for the next owner.
#[cfg(feature = "compliance")]
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_closed_journal_finishes_its_last_write_before_the_file_is_free() {
    use std::sync::atomic::Ordering::SeqCst;
    let d = dir("closed");
    let path = d.join("evidence.log");
    let hold = Arc::new(HeldSync::new(HELD));
    let j = Journal::open_with_held_sync(&path, "test/closed", Arc::clone(&hold)).unwrap();
    let last = tokio::spawn({ let j = Arc::clone(&j); async move { j.append(b"last".to_vec()).await } });
    let deadline = std::time::Instant::now() + std::time::Duration::from_secs(5);
    while hold.load(SeqCst) != REACHED {
        assert!(std::time::Instant::now() < deadline, "the append never reached its sync");
        tokio::time::sleep(std::time::Duration::from_millis(1)).await;
    }
    let lock = j.close().expect("open until now");
    assert_eq!(j.append(b"late".to_vec()).await, Err(JournalError::Closed));
    assert!(j.close().is_none(), "closed twice");
    let released = |lock, ms| crate::agent::lifecycle::released_within(None, Vec::new(), vec![lock], "test/closed", std::time::Duration::from_millis(ms));
    assert!(!released(lock, 50).await, "released with a write at the disk");
    assert!(Journal::open(&path, "test/closed").is_err(), "a second owner under a write");
    hold.store(0, SeqCst);
    assert!(last.await.unwrap().is_ok(), "the last record is answered");
    let next = Journal::open(&path, "test/closed").expect("free while the old handle is kept");
    assert_eq!(read_journal(&path).unwrap(), vec![b"last".to_vec()]);
    // A write under way when the wait begins: at its end the file is free at once, without another try.
    let more = next.append_later(b"more".to_vec(), true).unwrap();
    assert!(released(next.close().unwrap(), 5_000).await, "the write is done");
    drop(Journal::open(&path, "test/closed").expect("free as soon as the wait has ended"));
    assert_eq!(read_journal(&path).unwrap(), vec![b"last".to_vec(), b"more".to_vec()]);
    drop(more);
    let _ = std::fs::remove_dir_all(&d);
}
