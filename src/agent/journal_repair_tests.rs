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
    assert_eq!(steps, ["compact.sync", "anew.rename", "parent.sync"], "synced, renamed, and the name synced, before the first append");
    assert_eq!(j.append(b"four".to_vec()).await.unwrap().seq, 1);
    drop(j);
    assert_eq!(read_journal(&path).unwrap(), [b"one".to_vec(), b"four".to_vec()], "`two` read back and is gone all the same");
    drop(anew(&[], Hooks::default()).unwrap());
    assert!(read_journal(&path).unwrap().is_empty(), "with nothing to say it is empty");
    let _ = std::fs::remove_dir_all(&d);
}

/// **A compaction replaces only the file its writer writes to** (#1088): another of that name, under the mount point of an unmounted
/// volume, stays as it is, and the writer goes on with its own. Seen failing first: the other was compacted, and the writer went on in it.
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
    j.append(b"three".to_vec()).await.unwrap();
    let (other, own) = (std::fs::read(&path).unwrap(), read_journal(&away.join("head.journal")).unwrap());
    let _ = std::fs::remove_dir_all(&d);
    assert!(matches!(&said, Ok(RewriteOutcome::Unchanged(why)) if why.contains("another file")), "{said:?}");
    assert_eq!((other == old, own), (true, vec![b"one".to_vec(), b"two".to_vec(), b"three".to_vec()]));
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
    assert_eq!(&trace[dirs..], ["parent.sync", "append.sync"], "every directory first: {trace:?}");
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
    assert!(trace[..trace.len() - 1].iter().all(|o| *o == "dir.sync") && trace.len() > 1, "{trace:?}");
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
    let released = |j| crate::agent::lifecycle::released_within(None, vec![j], "test/released", std::time::Duration::from_millis(50));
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
