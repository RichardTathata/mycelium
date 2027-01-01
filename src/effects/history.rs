//! **Where the history of external effects begins.** An effect outside the fleet is carried out once because its operation is remembered. A memory that is missing
//! and silently begun anew takes every operation of the past for a new one. So a ledger says in its first record where its history begins, and one that does
//! not is refused, by name ([`ExternalRefusal::NoHistory`]).
//!
//! A history begins in one of two ways, each asked for apart from the open:
//! - **declared new** ([`declare_new`], `mycelium effects new`): the operator says that there is none;
//! - **imported** ([`import_2_x`], `mycelium effects import`): from the ledger of a 2.x release, whole or not at all. What was done stays
//!   done. An effect that was in flight is `unknown`, and so is probed or settled by an operator, never sent as a new one.
//!
//! This is the one place that reads a 2.x ledger.

use super::external::{ExternalRefusal, Stored};
use crate::agent::journal::{begins_as_one, frame, read_journal};
use mycelium_core::persistence::OwnershipLock;
use serde::{Deserialize, Serialize};
use sha2::{Digest, Sha256};
use std::collections::BTreeMap;
use std::path::{Path, PathBuf};

/// The first record of a ledger.
#[derive(Serialize, Deserialize)]
struct Beginning {
    /// The form of the records behind it.
    effects_ledger: u32,
    history: How,
}

#[derive(Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
enum How {
    New,
    /// From the ledger of a 2.x release with this SHA-256.
    Imported { sha256: String, records: u64, operations: u64, unknown: Vec<String> },
}

const FORM: u32 = 1;

/// What an import did, or would do.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Imported {
    /// The records read: each change of an operation is one.
    pub records: u64,
    /// The operations written, each as its last record has it.
    pub operations: u64,
    /// **The operations whose outcome is not known**, `unresolved` ones included: probe them, or settle them by hand. None is sent as a new one.
    pub unknown: Vec<String>,
    /// The ledger held this import already; nothing was written.
    pub already: bool,
}

fn no_history(path: &Path, why: &str) -> ExternalRefusal {
    ExternalRefusal::NoHistory(format!(
        "{} {why}. If external effects were ever carried out from here, put its ledger back: is its volume mounted, is the path right? That of a 2.x release comes over with \
         `mycelium effects import <2.x ledger> <new ledger>`. Only if none ever was, say so once: `mycelium effects new {0}`",
        path.display()
    ))
}

fn failed(what: &str, path: &Path, e: impl std::fmt::Display) -> ExternalRefusal {
    ExternalRefusal::Ledger(format!("{what} {}: {e}", path.display()))
}

/// Whether a ledger of this release stands at `path`, before anything there is opened for writing.
pub(super) fn there(path: &Path) -> Result<(), ExternalRefusal> {
    use std::io::Read as _;
    let mut begun = Vec::new();
    match std::fs::File::open(path) {
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => return Err(no_history(path, "is not there")),
        Err(e) => return Err(failed("open", path, e)),
        Ok(f) => f.take(64).read_to_end(&mut begun).map_err(|e| failed("read", path, e))?,
    };
    if begun.is_empty() {
        return Err(no_history(path, "is empty"));
    }
    if !begins_as_one(&begun) && is_2_x(path)? {
        return Err(no_history(path, "is the ledger of a 2.x release, which this one does not read"));
    }
    Ok(())
}

/// Whether the first record of a ledger, `first`, says where its history begins.
pub(super) fn begins(path: &Path, first: Option<&Vec<u8>>) -> Result<(), ExternalRefusal> {
    match first.map(|f| serde_json::from_slice::<Beginning>(f)) {
        Some(Ok(b)) if b.effects_ledger == FORM => Ok(()),
        Some(Ok(b)) => Err(failed("read", path, format!("its records are in form {}, of a later release", b.effects_ledger))),
        _ => Err(no_history(path, "does not say where its history begins")),
    }
}

/// Whether the ledger at `path`, with `records`, is the one of the destination whose dedup scope is `scope`. One that holds records, and none of this destination, is another's: with
/// it every effect of this one would be new. One with no record yet is anybody's.
pub(super) fn is_of<'a>(path: &Path, scope: &str, records: impl Iterator<Item = &'a Stored>) -> Result<(), ExternalRefusal> {
    let mut others: Vec<&str> = Vec::new();
    for r in records {
        if r.dedup_scope == scope {
            return Ok(());
        }
        if !others.contains(&r.dedup_scope.as_str()) {
            others.push(&r.dedup_scope);
        }
    }
    if others.is_empty() {
        return Ok(());
    }
    Err(ExternalRefusal::NoHistory(format!(
        "{} is the ledger of `{}`, and holds nothing of `{scope}`, the destination that it was opened for. Give this destination its own ledger; if it is the same one under a new \
         name, give it the dedup scope it had",
        path.display(),
        others.join("`, `")
    )))
}

/// **Say that there is no history**: begin an empty ledger at `path`, for a [`Reconciler`](super::Reconciler) whose external effects were never carried out before. Done once, by
/// whoever knows that; refused where anything stands at the path, an empty file and one that cannot be read included, and the refusal says which; and where its directory is not
/// there, which is what a volume that is not mounted looks like.
///
/// **Do not put this in front of every open.** A program that does so says at each start that there is no history, also on the day the ledger was lost, and then sends
/// every effect of the past again. `mycelium effects new <ledger>` is this, for an operator's hand.
pub fn declare_new(path: impl AsRef<Path>) -> Result<(), ExternalRefusal> {
    let path = path.as_ref();
    let begun = frame(&serde_json::to_vec(&Beginning { effects_ledger: FORM, history: How::New }).map_err(|e| failed("begin", path, e))?);
    place(path, &begun.map_err(|e| failed("begin", path, e))?)
}

/// What stands at `path`, in words, where a new ledger was to be put.
fn what_stands(path: &Path) -> String {
    match std::fs::read(path) {
        Ok(b) if b.is_empty() => "an empty file stands there, which may be what is left of a ledger".into(),
        Ok(b) if begins_as_one(&b) => "a ledger stands there".into(),
        Ok(_) => "a file stands there that is no ledger of this release".into(),
        Err(e) => format!("something stands there that cannot be read ({e})"),
    }
}

/// Put `file` at `path`, whole, where nothing stands: written beside it and linked, so that a crash leaves no half of it and two who do it at once make one.
fn place(path: &Path, file: &[u8]) -> Result<(), ExternalRefusal> {
    use std::io::Write as _;
    let refuse = || ExternalRefusal::Ledger(format!("{}: {}. Nothing was changed; move it away if you are sure of it", path.display(), what_stands(path)));
    if path.symlink_metadata().is_ok() {
        return Err(refuse());
    }
    if let Some(dir) = path.parent().filter(|d| !d.as_os_str().is_empty() && !d.is_dir()) {
        return Err(failed("begin", path, format!("the directory {} is not there. If it is on a volume, mount that first; otherwise make it", dir.display())));
    }
    let mut beside = path.as_os_str().to_owned();
    beside.push(format!(".{}.tmp", std::process::id()));
    let beside = PathBuf::from(beside);
    let placed = (|| {
        let mut f = mycelium_core::owner_only::create(&beside)?;
        f.write_all(file)?;
        f.sync_all()?;
        std::fs::hard_link(&beside, path)
    })();
    let _ = std::fs::remove_file(&beside);
    match placed.and_then(|()| mycelium_core::persistence::sync_parent_dir(path)) {
        Ok(()) => Ok(()),
        Err(e) if e.kind() == std::io::ErrorKind::AlreadyExists => Err(refuse()),
        Err(e) => Err(failed("begin", path, e)),
    }
}

/// The records of a 2.x ledger: for each a length, four bytes, and the record. `Err` with the place where it is not read whole.
fn records_of_2_x(file: &[u8]) -> Result<Vec<Stored>, String> {
    let (mut at, mut records) = (0usize, Vec::new());
    while at < file.len() {
        let end = file.get(at..at + 4).map(|l| at + 4 + u32::from_le_bytes(l.try_into().expect("four bytes")) as usize).filter(|end| *end <= file.len());
        let Some(end) = end else {
            return Err(format!("it ends inside record {}, at byte {at}: a crash left its last write unfinished. Open it once with the 2.x release that wrote it, which repairs it", records.len()));
        };
        match serde_json::from_slice::<Stored>(&file[at + 4..end]) {
            Ok(r) if r.is_known() => records.push(r),
            Ok(r) => return Err(format!("record {} at byte {at}, of operation {}, has a class or a state that is not known", records.len(), r.operation_id)),
            Err(e) => return Err(format!("record {} at byte {at} is none of a 2.x ledger's ({e})", records.len())),
        }
        at = end;
    }
    Ok(records)
}

/// Whether `path` begins with a record of a 2.x ledger.
fn is_2_x(path: &Path) -> Result<bool, ExternalRefusal> {
    let file = std::fs::read(path).map_err(|e| failed("read", path, e))?;
    let first = file.first_chunk::<4>().and_then(|l| file.get(4..4 + u32::from_le_bytes(*l) as usize));
    Ok(first.is_some_and(|r| serde_json::from_slice::<Stored>(r).is_ok()))
}

/// **Bring over the history of the ledger that a 2.x release wrote at `from`**, into a ledger of this release at `to`: offline, with neither in use. It reads `from` whole or
/// writes nothing, and never changes it. **The age of an unknown outcome counts from the import**: its probe budget was set for a node that runs, and by now would be spent before
/// the first probe. The probes that 2.x made still count. Run again it changes nothing ([`Imported::already`]). `dry`: say what it would do, and write nothing.
/// `mycelium effects import` is this, for an operator's hand.
pub fn import_2_x(from: impl AsRef<Path>, to: impl AsRef<Path>, dry: bool) -> Result<Imported, ExternalRefusal> {
    let (from, to) = (from.as_ref(), to.as_ref());
    if !from.exists() {
        return Err(failed("read", from, "it is not there"));
    }
    // A 2.x node that still runs holds it.
    let _held = OwnershipLock::acquire(from).map_err(|e| failed("import", from, e))?;
    let file = std::fs::read(from).map_err(|e| failed("read", from, e))?;
    if begins_as_one(&file) {
        return Err(failed("import", from, "it is a ledger of this release already"));
    }
    let records = records_of_2_x(&file).map_err(|why| failed("import", from, format!("{why}. Nothing was written")))?;
    if records.is_empty() {
        return Err(failed("import", from, "it holds no record. If no external effect was ever carried out, say so with `mycelium effects new`"));
    }
    let count = records.len() as u64;
    let now_ms = mycelium_core::sim_seam::wall_now_ms();
    // The last record of an operation is how it stands.
    let mut last: BTreeMap<String, Stored> = BTreeMap::new();
    for mut r in records {
        // Sent, and no answer written: its outcome is not known.
        if r.state == "prepared" {
            r.state = "unknown".into();
        }
        if r.state == "unknown" {
            r.first_unknown_at_ms = Some(now_ms);
        }
        last.insert(r.operation_id.clone(), r);
    }
    let unknown: Vec<String> = last.values().filter(|r| r.outcome_unknown()).map(|r| r.operation_id.clone()).collect();
    let sha256: String = Sha256::digest(&file).iter().map(|b| format!("{b:02x}")).collect();
    let done = Imported { records: count, operations: last.len() as u64, unknown: unknown.clone(), already: false };
    if to.symlink_metadata().is_ok() {
        let first = read_journal(to).ok().and_then(|frames| serde_json::from_slice::<Beginning>(frames.first()?).ok());
        return match first.map(|b| b.history) {
            Some(How::Imported { sha256: held, .. }) if held == sha256 => Ok(Imported { already: true, ..done }),
            _ => Err(failed("import into", to, format!("{}, and not this import. Nothing was changed", what_stands(to)))),
        };
    }
    if dry {
        return Ok(done);
    }
    let begun = Beginning { effects_ledger: FORM, history: How::Imported { sha256, records: count, operations: done.operations, unknown } };
    let mut out = frame(&serde_json::to_vec(&begun).map_err(|e| failed("write", to, e))?).map_err(|e| failed("write", to, e))?;
    for r in last.values() {
        out.extend(frame(&serde_json::to_vec(r).map_err(|e| failed("write", to, e))?).map_err(|e| failed("write", to, e))?);
    }
    place(to, &out)?;
    Ok(done)
}

/// `mycelium effects …`: the exit code. 0: done, or nothing to do; 1: refused; 2: not understood.
pub fn cli(args: &[String]) -> i32 {
    const USAGE: &str = "Usage: mycelium effects new <ledger>
       mycelium effects import <2.x ledger> <new ledger> [--dry-run]

  new      say that no external effect was ever carried out from here: begin an empty ledger
  import   bring over which external effects a 2.x node has carried out. Both nodes are stopped.
           --dry-run says what it would do, and writes nothing";
    let paths: Vec<&str> = args.iter().map(String::as_str).filter(|a| *a != "--dry-run").collect();
    let dry = paths.len() < args.len();
    let (said, code) = match paths[..] {
        ["new", ledger] if !dry && !ledger.starts_with('-') => match declare_new(Path::new(ledger)) {
            Ok(()) => (format!("{ledger}: a new ledger, with no history"), 0),
            Err(e) => (e.to_string(), 1),
        },
        ["import", from, to] if !from.starts_with('-') && !to.starts_with('-') => match import_2_x(Path::new(from), Path::new(to), dry) {
            Ok(i) => (told(&i, from, to, dry), 0),
            Err(e) => (e.to_string(), 1),
        },
        ["--help" | "-h"] => (USAGE.to_string(), 0),
        _ => (USAGE.to_string(), 2),
    };
    if code == 0 { println!("{said}") } else { eprintln!("{said}") }
    code
}

fn told(i: &Imported, from: &str, to: &str, dry: bool) -> String {
    let what = match (i.already, dry) {
        (true, _) => "holds this import already; nothing was written",
        (false, true) => "would be written; nothing was",
        (false, false) => "is written",
    };
    let mut said = format!("{from}: {} records read, of {} operations\n{to}: {what}", i.records, i.operations);
    if i.unknown.is_empty() {
        said.push_str("\nNo operation is of unknown outcome");
    } else {
        said.push_str(&format!(
            "\n{} of unknown outcome. Ask the destination what became of each, with a probe or by hand; none is sent again as new. The time a probe may take (`max_age_ms`) counts \
             from this import:",
            i.unknown.len()
        ));
        for op in &i.unknown {
            said.push_str(&format!("\n  {op}"));
        }
    }
    said
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::effects::{Effect, EffectClass, EffectRefusal, EffectState, ExternalDestination, ExternalEffect, IdempotencyKey, ProbeAnswer, ProbeBudget, Reconciler};
    use crate::{DedupOutcome, DestinationCommit, EgressPolicy, OperationId};
    use std::sync::atomic::{AtomicU64, Ordering};
    use std::sync::Arc;

    /// A destination that counts what reaches it.
    #[derive(Default)]
    struct Sends(AtomicU64);
    impl ExternalDestination for Sends {
        fn identity(&self) -> &str { "payments" }
        fn dedup_scope(&self) -> &str { "payments" }
        fn host(&self) -> Option<&str> { None }
        fn send(&self, _: &IdempotencyKey, _: &Effect) -> Result<DestinationCommit, EffectRefusal> {
            self.0.fetch_add(1, Ordering::SeqCst);
            Ok(DestinationCommit::new("payments", DedupOutcome::Fresh))
        }
        fn observe(&self, _: &IdempotencyKey) -> ProbeAnswer { ProbeAnswer::Done }
    }

    fn of_2_46() -> PathBuf {
        Path::new(env!("CARGO_MANIFEST_DIR")).join("tests/fixtures/effects/2.46/ledger.journal")
    }

    fn fresh(tag: &str) -> PathBuf {
        let d = std::env::temp_dir().join(format!("effects-history-{tag}-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&d);
        std::fs::create_dir_all(&d).unwrap();
        d
    }

    fn effect(op: &str, payload: &[u8], class: EffectClass) -> ExternalEffect {
        let op = OperationId::new(op);
        ExternalEffect { effect: Effect::new(op.clone(), crate::AttemptId::of(&op, 2), payload.to_vec()), class, probe_budget: ProbeBudget { max_probes: 3, max_age_ms: 3_600_000 }, composition: None }
    }

    fn open(path: &Path) -> Result<Reconciler<Sends>, ExternalRefusal> {
        Reconciler::open(path, Arc::new(Sends::default()), EgressPolicy::default())
    }

    /// **What a 2.x node did is not done again, and what was in flight is not sent as new.** The ledger is one that 2.46.0 wrote: two payments committed, two of unknown
    /// fate, one that failed, and one whose node was killed between the send and the answer. Seen failing first: with the ledger moved away all six were sent.
    #[tokio::test]
    async fn what_2_x_did_is_not_done_again_and_what_was_in_flight_is_not_sent_as_new() {
        let d = fresh("import");
        let (old, new) = (d.join("old.journal"), d.join("new.journal"));
        std::fs::copy(of_2_46(), &old).unwrap();
        let before = std::fs::read(&old).unwrap();
        assert!(matches!(open(&old), Err(ExternalRefusal::NoHistory(why)) if why.contains("2.x release") && why.contains("mycelium effects import")));
        let found = import_2_x(&old, &new, true).unwrap();
        assert!(!new.exists(), "a dry run writes nothing");
        assert_eq!((found.operations, &found.unknown[..]), (6, &["pay-3", "pay-4", "pay-6"].map(String::from)[..]));
        assert_eq!(import_2_x(&old, &new, false).unwrap(), found);
        let once = std::fs::read(&new).unwrap();
        assert_eq!(import_2_x(&old, &new, false).unwrap(), Imported { already: true, ..found });
        assert!(once == std::fs::read(&new).unwrap() && before == std::fs::read(&old).unwrap(), "nothing is changed");
        // The fixture is of the day it was written, and its budget is an hour.
        let now = mycelium_core::sim_seam::wall_now_ms();
        let imported = read_journal(&new).unwrap();
        for r in imported[1..].iter().map(|f| serde_json::from_slice::<Stored>(f).unwrap()).filter(|r| r.state == "unknown") {
            assert!(now - r.first_unknown_at_ms.unwrap() < 600_000, "{}: its age counts from the import", r.operation_id);
        }

        let r = open(&new).unwrap();
        let idem = || EffectClass::Idempotent { compensation: None };
        for (op, payload, class) in [("pay-1", b"5", idem()), ("pay-2", b"7", EffectClass::Irreversible)] {
            assert_eq!(r.apply(&effect(op, payload, class), None).await.unwrap().dedup, DedupOutcome::Replayed, "{op}");
        }
        for (op, payload, class) in [("pay-3", &b"lose"[..], idem()), ("pay-6", b"die", EffectClass::Irreversible)] {
            assert!(matches!(r.apply(&effect(op, payload, class), None).await, Err(ExternalRefusal::RetryWithoutProbe)), "{op}");
        }
        assert!(matches!(r.apply(&effect("pay-4", b"lose", EffectClass::Irreversible), None).await, Err(ExternalRefusal::Unresolved)));
        assert_eq!(r.destination().0.load(Ordering::SeqCst), 0, "nothing was sent");
        assert_eq!(r.probe(&OperationId::new("pay-3")).await.unwrap(), ProbeAnswer::Done);
        assert_eq!(r.record(&OperationId::new("pay-3")).unwrap().unwrap().state, EffectState::Committed);
        // It had failed with nothing at the destination, so it is open.
        r.apply(&effect("pay-5", b"fail", idem()), None).await.unwrap();
        assert_eq!(r.destination().0.load(Ordering::SeqCst), 1);
        drop(r);
        // Its history goes on, and the import still knows itself.
        assert!(import_2_x(&old, &new, false).unwrap().already);
        let _ = std::fs::remove_dir_all(&d);
    }

    /// **A ledger that is missing, empty or does not say where its history begins is refused**, and none is made. Said once to be new, it opens; said again it is refused, and
    /// whatever stands there is named. Seen failing first: an empty ledger was made, and every effect would have been sent again.
    #[tokio::test]
    async fn a_ledger_without_a_history_is_refused_until_it_is_declared_new() {
        let d = fresh("new");
        let path = d.join("ledger.journal");
        let why = |r: Result<Reconciler<Sends>, ExternalRefusal>| match r { Err(ExternalRefusal::NoHistory(why)) => why, Err(e) => panic!("{e}"), Ok(_) => panic!("opened") };
        assert!(why(open(&path)).contains("is not there") && !path.exists());
        std::fs::write(&path, b"").unwrap();
        assert!(why(open(&path)).contains("is empty"));
        let refused = |path: &Path| declare_new(path).unwrap_err().to_string();
        let unmounted = d.join("volume/ledger.journal");
        assert!(refused(&unmounted).contains("mount") && !d.join("volume").exists(), "a directory is not made in place of a volume");
        assert!(refused(&path).contains("an empty file stands there"));
        std::fs::write(&path, frame(b"{}").unwrap()).unwrap();
        assert!(why(open(&path)).contains("does not say where its history begins"));
        std::fs::remove_file(&path).unwrap();
        declare_new(&path).unwrap();
        assert!(refused(&path).contains("a ledger stands there"));
        open(&path).unwrap().apply(&effect("op-1", b"5", EffectClass::Irreversible), None).await.unwrap();
        // Another destination's ledger knows nothing of this one's effects.
        struct Orders;
        impl ExternalDestination for Orders {
            fn identity(&self) -> &str { "orders" }
            fn dedup_scope(&self) -> &str { "orders" }
            fn host(&self) -> Option<&str> { None }
            fn send(&self, _: &IdempotencyKey, _: &Effect) -> Result<DestinationCommit, EffectRefusal> { unreachable!() }
            fn observe(&self, _: &IdempotencyKey) -> ProbeAnswer { ProbeAnswer::Unknown }
        }
        let others = || Reconciler::open(&path, Arc::new(Orders), EgressPolicy::default());
        let deadline = std::time::Instant::now() + std::time::Duration::from_secs(20);
        let why = loop {
            match others() {
                Err(ExternalRefusal::NoHistory(why)) => break why,
                // The reconciler above lets go of the file as its writer ends.
                Err(e) if std::time::Instant::now() < deadline => { let _ = e; tokio::time::sleep(std::time::Duration::from_millis(10)).await }
                Err(e) => panic!("{e}"),
                Ok(_) => panic!("opened"),
            }
        };
        assert!(why.contains("`payments`") && why.contains("`orders`"), "{why}");
        #[cfg(unix)]
        {
            let link = d.join("link.journal");
            std::os::unix::fs::symlink(d.join("nowhere"), &link).unwrap();
            assert!(refused(&link).contains("cannot be read"));
        }
        let _ = std::fs::remove_dir_all(&d);
    }

    /// **A 2.x ledger is imported whole or not at all**: one that ends inside a record, holds what is none, or is of a state nobody knows is refused with the place, and nothing
    /// is written; so is another file where the new one was to go.
    #[test]
    fn a_2_x_ledger_that_cannot_be_read_whole_is_not_imported() {
        let d = fresh("whole");
        let (old, new) = (d.join("old.journal"), d.join("new.journal"));
        let good = std::fs::read(of_2_46()).unwrap();
        let odd = { let r = br#"{"not":"a record"}"#; [&good[..], &(r.len() as u32).to_le_bytes(), r].concat() };
        let unknown_state = {
            let (mut file, word) = (good.clone(), b"committed");
            let at = file.windows(word.len()).position(|w| w == word).unwrap();
            file[at..at + word.len()].copy_from_slice(b"commuted!");
            file
        };
        for (what, file, why) in [("torn", good[..good.len() - 3].to_vec(), "ends inside record"), ("odd", odd, "is none of a 2.x ledger's"), ("state", unknown_state, "not known"), ("empty", Vec::new(), "holds no record")] {
            std::fs::write(&old, &file).unwrap();
            let e = import_2_x(&old, &new, false).unwrap_err().to_string();
            assert!(e.contains(why) && !new.exists(), "{what}: {e}");
        }
        std::fs::write(&old, &good).unwrap();
        declare_new(&new).unwrap();
        assert!(import_2_x(&old, &new, false).unwrap_err().to_string().contains("not this import"));
        let _ = std::fs::remove_dir_all(&d);
    }

    #[test]
    fn the_commands_words_name_what_to_probe() {
        let i = Imported { records: 9, operations: 6, unknown: vec!["pay-3".into(), "pay-6".into()], already: false };
        let said = told(&i, "old", "new", false);
        assert!(said.contains("9 records read, of 6 operations") && said.contains("2 of unknown outcome") && said.ends_with("\n  pay-3\n  pay-6"), "{said}");
        let args = |a: &[&str]| a.iter().map(|a| a.to_string()).collect::<Vec<_>>();
        assert_eq!((cli(&args(&[])), cli(&args(&["new"])), cli(&args(&["new", "x", "--dry-run"])), cli(&args(&["--help"]))), (2, 2, 2, 0));
    }
}
