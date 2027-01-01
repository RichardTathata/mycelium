//! The SQLite reference destination.
//!
//! One table the crate owns — `effects_dedup(operation_id PRIMARY KEY, content_hash, attempt_id,
//! applied_at_unix_ms)` — and one rule: **the business change and the dedup row are written inside
//! the same `IMMEDIATE` transaction.** `IMMEDIATE` takes the write lock at `BEGIN`, so two appliers
//! racing on the same `operation_id` serialise at the database, and the second one reads the
//! first one's row rather than both applying.
//!
//! The business change is the caller's: a handler `Fn(&Transaction, &Effect) -> Result<(), String>`
//! that runs *inside* the transaction. If it errs, the transaction is dropped — SQLite rolls it back
//! — and no dedup row is left behind, which is what lets a retry start clean.
//!
//! **A database that does not say where its history begins is refused** ([`OpenError::NoHistory`]), and none is made by an open: a lost or replaced one would take
//! each operation of the past for a new one and carry it out again. [`SqliteDestination::declare_new`] says once that there is no history;
//! [`SqliteDestination::import_2_x`] marks the one that a 2.x release kept in this same database.
//!
//! A connection is opened per `apply`. That keeps [`SqliteDestination`] `Sync` (a `rusqlite`
//! connection is not) so it can be shared behind an `Arc` and used from a blocking thread; for a
//! reference destination the cost is noise, and it is documented here rather than hidden behind
//! a pool this crate does not need.

use crate::{Effect, EffectDestination, EffectRefusal};
use mycelium::{DedupOutcome, DestinationCommit};
use rusqlite::{Connection, OpenFlags, OptionalExtension, TransactionBehavior, params};
use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::time::Duration;

/// The caller's business change, run inside the destination's transaction.
pub type Handler = Arc<dyn Fn(&rusqlite::Transaction<'_>, &Effect) -> Result<(), String> + Send + Sync>;

/// A transactional SQLite destination.
pub struct SqliteDestination {
    path:     PathBuf,
    identity: String,
    handler:  Handler,
}

/// The form of the table this release keeps its history in.
const FORM: i64 = 1;
const DEDUP: &str = "CREATE TABLE effects_dedup (
     operation_id       TEXT PRIMARY KEY NOT NULL,
     content_hash       INTEGER NOT NULL,
     attempt_id         TEXT NOT NULL,
     applied_at_unix_ms INTEGER NOT NULL
 )";
/// One row: that the history of this database is known, and how it began.
const HISTORY: &str = "CREATE TABLE effects_history (
     one   INTEGER PRIMARY KEY CHECK (one = 1),
     form  INTEGER NOT NULL,
     began TEXT NOT NULL
 )";

/// Why a destination's database was not opened, declared new or imported.
#[derive(Debug)]
#[non_exhaustive]
pub enum OpenError {
    /// The database does not say where its history of committed operations begins, or is not there. What is there, and what to do.
    NoHistory(String),
    /// It is not as the call needs it; nothing was changed.
    Refused(String),
    /// SQLite's own answer.
    Sql(rusqlite::Error),
}

impl std::fmt::Display for OpenError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            Self::NoHistory(why) => write!(f, "no history of committed operations: {why}"),
            Self::Refused(why) => f.write_str(why),
            Self::Sql(e) => write!(f, "{e}"),
        }
    }
}
impl std::error::Error for OpenError {}

impl From<rusqlite::Error> for OpenError {
    fn from(e: rusqlite::Error) -> Self {
        Self::Sql(e)
    }
}

/// What [`SqliteDestination::import_2_x`] found.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct ImportedRows {
    /// The operations the table holds. All of them are committed: a row is written with the business change or not at all.
    pub operations: u64,
    /// The database was marked already, and nothing was written.
    pub already: bool,
    /// **The file may lack its last operations**: it is of SQLite's write-ahead mode, and no `-wal` lay beside it. That is as it should be after the last connection was closed in
    /// order; of a file that was copied while it was in use, what stood in the `-wal` is lost, and would be carried out again.
    pub without_its_wal: bool,
}

/// What a database holds of ours.
struct Holds {
    dedup: bool,
    form: Option<i64>,
}

fn holds(conn: &Connection) -> rusqlite::Result<Holds> {
    let table = |name: &str| conn.query_row("SELECT 1 FROM sqlite_master WHERE type = 'table' AND name = ?1", params![name], |_| Ok(())).optional().map(|t| t.is_some());
    let form = if table("effects_history")? { conn.query_row("SELECT form FROM effects_history", [], |r| r.get(0)).optional()? } else { None };
    Ok(Holds { dedup: table("effects_dedup")?, form })
}

/// Whether the file is of SQLite's write-ahead mode and has no `-wal` beside it. Asked before it is opened, which makes one.
fn without_its_wal(path: &Path) -> std::io::Result<bool> {
    let mut header = [0u8; 20];
    std::io::Read::read_exact(&mut std::fs::File::open(path)?, &mut header)?;
    let mut wal = path.as_os_str().to_owned();
    wal.push("-wal");
    // Bytes 18 and 19, the file format's write and read version, are 2 in that mode.
    Ok(header[18] == 2 && !Path::new(&wal).exists())
}

/// The database at `path`, which is never made here.
fn existing(path: &Path) -> rusqlite::Result<Connection> {
    Connection::open_with_flags(path, OpenFlags::SQLITE_OPEN_READ_WRITE | OpenFlags::SQLITE_OPEN_NO_MUTEX | OpenFlags::SQLITE_OPEN_URI)
}

impl SqliteDestination {
    /// Open the database at `path` and bind the business handler. `identity` is what every receipt names. Refused where the database, or its history, is not there
    /// ([`OpenError::NoHistory`]).
    pub fn open(
        path: impl AsRef<Path>,
        identity: impl Into<String>,
        handler: Handler,
    ) -> Result<Self, OpenError> {
        let path = path.as_ref().to_path_buf();
        let no_history = |why: &str| Err(OpenError::NoHistory(format!("{} {why}", path.display())));
        if !path.exists() {
            return no_history("is not there. If an operation was ever committed at this destination, put the database back: is its volume mounted, is the path right? Only if none ever was, say so once with `SqliteDestination::declare_new`");
        }
        match holds(&existing(&path)?)? {
            Holds { dedup: true, form: Some(FORM) } => Ok(Self { path, identity: identity.into(), handler }),
            Holds { form: Some(form), .. } if form != FORM => no_history(&format!("keeps its history in form {form}, of a later release")),
            Holds { dedup: true, .. } => no_history("holds the operations that a 2.x release committed. Bring them over once with `SqliteDestination::import_2_x`"),
            Holds { dedup: false, form: Some(_) } => no_history("has lost the table of its committed operations. Put the database back"),
            Holds { dedup: false, form: None } => no_history("holds no committed operation and does not say that there is none. Say so once with `SqliteDestination::declare_new`, or put the right database back"),
        }
    }

    /// **Say that no operation was ever committed at this destination**: begin its history in the database at `path`, which is made where none is. The application's own
    /// tables are not touched. Done once, by whoever knows that; refused where the database holds a history, one of a 2.x release included, and where the file is empty or
    /// cannot be read as a database, and the refusal says which.
    ///
    /// **Do not put this in front of every [`open`](Self::open).** A program that does so says at each start that there is no history, also on the day the database was
    /// lost, and then carries out every operation of the past again.
    pub fn declare_new(path: impl AsRef<Path>) -> Result<(), OpenError> {
        let path = path.as_ref();
        let refused = |why: &str| Err(OpenError::Refused(format!("{}: {why}. Nothing was changed", path.display())));
        match std::fs::metadata(path) {
            Ok(m) if m.len() == 0 => return refused("an empty file stands there, which may be what is left of a database"),
            Ok(_) => {}
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => {
                if let Some(dir) = path.parent().filter(|d| !d.as_os_str().is_empty() && !d.is_dir()) {
                    return refused(&format!("the directory {} is not there. If it is on a volume, mount that first; otherwise make it", dir.display()));
                }
                // The node's user's alone, and so are the files SQLite puts beside it.
                if let Err(e) = mycelium::owner_only::open(std::fs::OpenOptions::new().write(true).create_new(true), path) {
                    return refused(&format!("it cannot be made ({e})"));
                }
            }
            Err(e) => return refused(&format!("what stands there cannot be read ({e})")),
        }
        let mut conn = existing(path)?;
        let tx = conn.transaction_with_behavior(TransactionBehavior::Immediate)?;
        match holds(&tx)? {
            Holds { form: Some(_), .. } => return refused("it holds a history already"),
            Holds { dedup: true, .. } => return refused("it holds the operations that a 2.x release committed: bring them over with `SqliteDestination::import_2_x`"),
            Holds { dedup: false, form: None } => {}
        }
        tx.execute_batch(&format!("{DEDUP}; {HISTORY}; INSERT INTO effects_history VALUES (1, {FORM}, 'new');"))?;
        Ok(tx.commit()?)
    }

    /// **Bring over the history that a 2.x release kept in the database at `path`**: offline, in place. It reads every row, and marks the table as this release's only if
    /// each is one; the application's own tables are not touched. Run again it changes nothing ([`ImportedRows::already`]). `dry`: say what it would do, and write
    /// nothing.
    pub fn import_2_x(path: impl AsRef<Path>, dry: bool) -> Result<ImportedRows, OpenError> {
        let path = path.as_ref();
        let refused = |why: String| Err(OpenError::Refused(format!("{}: {why}. Nothing was changed", path.display())));
        if !path.exists() {
            return refused("it is not there".into());
        }
        let without_its_wal = without_its_wal(path).unwrap_or(false);
        let mut conn = existing(path)?;
        let tx = conn.transaction_with_behavior(TransactionBehavior::Immediate)?;
        let held = holds(&tx)?;
        if !held.dedup {
            return refused("it holds no operation that a 2.x release committed".into());
        }
        let sound: String = tx.query_row("PRAGMA quick_check(1)", [], |r| r.get(0))?;
        if sound != "ok" {
            return refused(format!("the database is damaged ({sound})"));
        }
        let mut operations = 0u64;
        {
            let mut rows = tx.prepare("SELECT operation_id, content_hash, attempt_id, applied_at_unix_ms FROM effects_dedup ORDER BY rowid")?;
            let mut rows = rows.query([])?;
            while let Some(r) = rows.next()? {
                let read = r.get::<_, String>(0).and_then(|_| r.get::<_, i64>(1)).and_then(|_| r.get::<_, String>(2)).and_then(|_| r.get::<_, i64>(3));
                if let Err(e) = read {
                    return refused(format!("row {} of its committed operations is not one of a 2.x release's ({e})", operations + 1));
                }
                operations += 1;
            }
        }
        match held.form {
            Some(FORM) => return Ok(ImportedRows { operations, already: true, without_its_wal }),
            Some(form) => return refused(format!("it keeps its history in form {form}, of a later release")),
            None => {}
        }
        if !dry {
            tx.execute_batch(&format!("{HISTORY}; INSERT INTO effects_history VALUES (1, {FORM}, 'imported from 2.x');"))?;
            tx.commit()?;
        }
        Ok(ImportedRows { operations, already: false, without_its_wal })
    }

    /// Where the database lives.
    pub fn path(&self) -> &Path {
        &self.path
    }

    fn connect(&self) -> rusqlite::Result<Connection> {
        // One that is gone is not made anew: it would hold no operation of the past.
        let conn = existing(&self.path)?;
        // A second applier waits for the first's transaction rather than failing on `SQLITE_BUSY`.
        conn.busy_timeout(Duration::from_secs(5))?;
        Ok(conn)
    }

    /// How many dedup rows the destination holds — for inspection and tests.
    pub fn committed_count(&self) -> rusqlite::Result<u64> {
        let conn = self.connect()?;
        conn.query_row("SELECT COUNT(*) FROM effects_dedup", [], |r| r.get::<_, i64>(0)).map(|n| n as u64)
    }
}

fn failed(e: impl std::fmt::Display) -> EffectRefusal {
    EffectRefusal::Failed(e.to_string())
}

impl EffectDestination for SqliteDestination {
    fn identity(&self) -> &str {
        &self.identity
    }

    fn apply(&self, effect: &Effect) -> Result<DestinationCommit, EffectRefusal> {
        let mut conn = self.connect().map_err(failed)?;
        // The write lock now, not at the first write: the dedup *read* below must see any competing
        // applier's committed row, and `DEFERRED` would let two readers both see nothing.
        let tx = conn.transaction_with_behavior(TransactionBehavior::Immediate).map_err(failed)?;

        let op = effect.operation_id.as_str();
        let existing: Option<i64> = tx
            .query_row(
                "SELECT content_hash FROM effects_dedup WHERE operation_id = ?1",
                params![op],
                |r| r.get(0),
            )
            .optional()
            .map_err(failed)?;

        match existing {
            // Already committed with this content: a replay. Nothing is applied again.
            Some(h) if h as u64 == effect.content_hash => {
                tx.commit().map_err(failed)?;
                Ok(DestinationCommit::new(&self.identity, DedupOutcome::Replayed))
            }
            // Already committed with other content: refused, and the first version stands.
            Some(h) => {
                drop(tx); // rollback
                Err(EffectRefusal::Conflict {
                    operation_id: effect.operation_id.clone(),
                    committed_hash: h as u64,
                    presented_hash: effect.content_hash,
                })
            }
            // Fresh: the business change, then the dedup row, one commit.
            None => {
                if let Err(e) = (self.handler)(&tx, effect) {
                    drop(tx); // rollback: whatever the handler wrote goes with it
                    return Err(EffectRefusal::Failed(e));
                }
                let applied_at_unix_ms = std::time::SystemTime::now()
                    .duration_since(std::time::UNIX_EPOCH)
                    .map(|d| d.as_millis() as i64)
                    .unwrap_or(0);
                tx.execute(
                    "INSERT INTO effects_dedup (operation_id, content_hash, attempt_id, applied_at_unix_ms)
                     VALUES (?1, ?2, ?3, ?4)",
                    params![op, effect.content_hash as i64, effect.attempt_id.as_str(), applied_at_unix_ms],
                )
                .map_err(failed)?;
                tx.commit().map_err(failed)?;
                Ok(DestinationCommit::new(&self.identity, DedupOutcome::Fresh))
            }
        }
    }
}

/// The SQLite destination as an **external** one (adopter-surface X5): local, so no host for the egress
/// gate; its probe is the dedup row — a key with a row is `Done`, without one `NotDone`, and a database
/// that cannot be read answers `Unknown`.
impl crate::external::ExternalDestination for SqliteDestination {
    fn identity(&self) -> &str {
        &self.identity
    }
    fn dedup_scope(&self) -> &str {
        &self.identity
    }
    fn host(&self) -> Option<&str> {
        None
    }
    fn send(&self, _key: &crate::external::IdempotencyKey, effect: &Effect) -> Result<DestinationCommit, EffectRefusal> {
        self.apply(effect)
    }
    fn observe(&self, key: &crate::external::IdempotencyKey) -> crate::external::ProbeAnswer {
        let Ok(conn) = self.connect() else { return crate::external::ProbeAnswer::Unknown };
        match conn
            .query_row("SELECT 1 FROM effects_dedup WHERE operation_id = ?1", params![key.operation_id.as_str()], |_| Ok(()))
            .optional()
        {
            Ok(Some(())) => crate::external::ProbeAnswer::Done,
            Ok(None) => crate::external::ProbeAnswer::NotDone,
            Err(_) => crate::external::ProbeAnswer::Unknown,
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::apply_within;
    use mycelium::{AttemptId, OperationId};
    use std::sync::atomic::{AtomicU64, Ordering};

    static SEQ: AtomicU64 = AtomicU64::new(0);

    fn temp(name: &str) -> PathBuf {
        let dir = std::env::temp_dir().join(format!(
            "mycelium-effects-{name}-{}-{}",
            std::process::id(),
            SEQ.fetch_add(1, Ordering::Relaxed)
        ));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        dir.join("effects.sqlite")
    }

    /// [`temp`], with a history that begins here.
    fn begun(name: &str) -> PathBuf {
        let path = temp(name);
        SqliteDestination::declare_new(&path).unwrap();
        path
    }

    /// The business change: one row per applied effect, in a table the handler creates on demand.
    fn ledger_handler() -> Handler {
        Arc::new(|tx: &rusqlite::Transaction<'_>, e: &Effect| {
            tx.execute_batch(
                "CREATE TABLE IF NOT EXISTS ledger_entries (operation_id TEXT NOT NULL, payload BLOB NOT NULL);",
            )
            .map_err(|e| e.to_string())?;
            if e.payload == b"boom" {
                return Err("the business change refused this payload".into());
            }
            tx.execute(
                "INSERT INTO ledger_entries (operation_id, payload) VALUES (?1, ?2)",
                params![e.operation_id.as_str(), e.payload],
            )
            .map_err(|e| e.to_string())?;
            // A handler that wrote its row and *then* failed: the row must go with the transaction.
            if e.payload == b"write-then-fail" {
                return Err("failed after writing".into());
            }
            Ok(())
        })
    }

    fn dest(name: &str) -> SqliteDestination {
        SqliteDestination::open(begun(name), format!("ledger-{name}"), ledger_handler()).unwrap()
    }

    fn effect(op: &str, attempt: u32, payload: &[u8]) -> Effect {
        let op = OperationId::new(op);
        Effect::new(op.clone(), AttemptId::of(&op, attempt), payload.to_vec())
    }

    fn business_rows(d: &SqliteDestination) -> i64 {
        d.connect()
            .unwrap()
            .query_row("SELECT COUNT(*) FROM ledger_entries", [], |r| r.get(0))
            .unwrap_or(0)
    }

    /// **The contract's first line.** The same operation retried — another attempt, another
    /// worker, later — is `Replayed`, and the business change happened exactly once.
    #[test]
    fn a_retry_with_the_same_content_is_replayed_and_applies_nothing_twice() {
        let d = dest("replay");
        let first = d.apply(&effect("op-1", 1, b"credit 5")).unwrap();
        assert_eq!(first.dedup, DedupOutcome::Fresh);
        assert_eq!(first.destination, "ledger-replay", "the receipt names the destination");

        let again = d.apply(&effect("op-1", 2, b"credit 5")).unwrap();
        assert_eq!(again.dedup, DedupOutcome::Replayed);
        assert_eq!(business_rows(&d), 1, "one effect, however many attempts");
        assert_eq!(d.committed_count().unwrap(), 1);
    }

    /// **Same identity, different content is a conflict**, and the first version stands.
    #[test]
    fn a_retry_with_different_content_is_a_conflict_and_applies_nothing() {
        let d = dest("conflict");
        d.apply(&effect("op-1", 1, b"credit 5")).unwrap();
        let err = d.apply(&effect("op-1", 2, b"credit 50")).unwrap_err();
        match err {
            EffectRefusal::Conflict { committed_hash, presented_hash, .. } => {
                assert_eq!(committed_hash, mycelium::content_hash("op-1", b"credit 5", false));
                assert_eq!(presented_hash, mycelium::content_hash("op-1", b"credit 50", false));
            }
            other => panic!("expected Conflict, got {other:?}"),
        }
        assert_eq!(business_rows(&d), 1, "the second version was not applied");
    }

    /// **A failed business change leaves no dedup row**, so a later retry is `Fresh` — not a false
    /// `Replayed` that would make the effect vanish.
    #[test]
    fn a_failed_business_change_commits_no_dedup_row() {
        let d = dest("failed");
        let err = d.apply(&effect("op-1", 1, b"boom")).unwrap_err();
        assert!(matches!(err, EffectRefusal::Failed(_)));
        assert_eq!(d.committed_count().unwrap(), 0, "no dedup row for a change that did not happen");

        let retry = d.apply(&effect("op-1", 2, b"credit 5")).unwrap();
        assert_eq!(retry.dedup, DedupOutcome::Fresh, "the retry starts clean");
        assert_eq!(business_rows(&d), 1);
    }

    /// **The two commit together or not at all.** A handler that wrote its row and then failed
    /// leaves neither the row nor the dedup entry — the transaction is the unit.
    #[test]
    fn the_business_change_and_the_dedup_row_commit_together() {
        let d = dest("atomic");
        let err = d.apply(&effect("op-1", 1, b"write-then-fail")).unwrap_err();
        assert!(matches!(err, EffectRefusal::Failed(_)));
        assert_eq!(business_rows(&d), 0, "the written row was rolled back with the transaction");
        assert_eq!(d.committed_count().unwrap(), 0);
    }

    /// The dedup row is durable: a reopened destination still knows what it committed.
    #[test]
    fn a_reopened_destination_remembers_what_it_committed() {
        let path = begun("reopen");
        {
            let d = SqliteDestination::open(&path, "ledger", ledger_handler()).unwrap();
            assert_eq!(d.apply(&effect("op-1", 1, b"credit 5")).unwrap().dedup, DedupOutcome::Fresh);
        }
        let d = SqliteDestination::open(&path, "ledger", ledger_handler()).unwrap();
        assert_eq!(d.apply(&effect("op-1", 2, b"credit 5")).unwrap().dedup, DedupOutcome::Replayed);
        assert_eq!(business_rows(&d), 1);
    }

    /// Two appliers racing on one operation serialise at the database: exactly one is `Fresh`.
    #[test]
    fn two_appliers_racing_on_one_operation_yield_exactly_one_fresh() {
        let d = Arc::new(dest("race"));
        let mut handles = Vec::new();
        for attempt in 1..=8u32 {
            let d = Arc::clone(&d);
            handles.push(std::thread::spawn(move || d.apply(&effect("op-1", attempt, b"credit 5")).unwrap().dedup));
        }
        let outcomes: Vec<DedupOutcome> = handles.into_iter().map(|h| h.join().unwrap()).collect();
        let fresh = outcomes.iter().filter(|o| **o == DedupOutcome::Fresh).count();
        assert_eq!(fresh, 1, "one applier applied; the rest replayed: {outcomes:?}");
        assert_eq!(business_rows(&d), 1);
    }

    /// **A timeout is `DeliveryUnknown`, never "nothing happened".** The slow first attempt commits
    /// after the caller stopped waiting, and the retry that resolves it comes back `Replayed`.
    #[tokio::test]
    async fn a_timed_out_apply_is_unknown_and_a_retry_resolves_it() {
        let slow: Handler = Arc::new(|tx: &rusqlite::Transaction<'_>, e: &Effect| {
            tx.execute_batch(
                "CREATE TABLE IF NOT EXISTS ledger_entries (operation_id TEXT NOT NULL, payload BLOB NOT NULL);",
            )
            .map_err(|e| e.to_string())?;
            std::thread::sleep(Duration::from_millis(300));
            tx.execute(
                "INSERT INTO ledger_entries (operation_id, payload) VALUES (?1, ?2)",
                params![e.operation_id.as_str(), e.payload],
            )
            .map_err(|e| e.to_string())?;
            Ok(())
        });
        let d = Arc::new(SqliteDestination::open(begun("timeout"), "ledger", slow).unwrap());

        let first = apply_within(Arc::clone(&d), effect("op-1", 1, b"credit 5"), Duration::from_millis(20)).await;
        assert_eq!(first, Err(EffectRefusal::DeliveryUnknown), "the deadline passed; the fate is unknown");

        // The first attempt is still running on its blocking thread and will commit.
        tokio::time::sleep(Duration::from_millis(600)).await;
        let retry = d.apply(&effect("op-1", 2, b"credit 5")).unwrap();
        assert_eq!(retry.dedup, DedupOutcome::Replayed, "the retry resolves the unknown");
        assert_eq!(business_rows(&d), 1, "and the effect happened exactly once");
    }

    /// A database made here is the node's user's alone to read; one that was there is the application's, and keeps its mode. Seen failing first: 0644.
    #[cfg(unix)]
    #[test]
    fn a_database_made_here_is_its_users_alone_and_the_applications_is_left() {
        use std::os::unix::fs::PermissionsExt as _;
        let mode = |p: &std::path::Path| std::fs::metadata(p).unwrap().permissions().mode() & 0o777;
        let path = begun("modes");
        let made = mode(&path);
        std::fs::set_permissions(&path, std::fs::Permissions::from_mode(0o640)).unwrap();
        let _ = SqliteDestination::open(&path, "ledger", ledger_handler()).unwrap();
        assert_eq!((made, mode(&path)), (0o600, 0o640));
    }

    /// The database that 2.46.0 wrote, copied: two orders committed.
    fn of_2_46(name: &str) -> PathBuf {
        let path = temp(name);
        std::fs::create_dir_all(path.parent().unwrap()).unwrap();
        std::fs::copy(Path::new(env!("CARGO_MANIFEST_DIR")).join("../tests/fixtures/effects/2.46/effects.sqlite"), &path).unwrap();
        path
    }

    fn orders(path: &Path) -> i64 {
        Connection::open(path).unwrap().query_row("SELECT COUNT(*) FROM orders", [], |r| r.get(0)).unwrap()
    }

    /// The business change of the 2.46 fixture.
    fn order_handler() -> Handler {
        Arc::new(|tx, e| tx.execute("INSERT INTO orders VALUES (?1)", params![String::from_utf8_lossy(&e.payload)]).map(|_| ()).map_err(|e| e.to_string()))
    }

    /// **An operation that a 2.x release committed is not carried out again**: without the import the database is refused, by name; with it the operation is `Replayed`, the
    /// application's rows are as they were, and a new one is taken. A dry run writes nothing, and a second import changes nothing. Seen failing first: nothing was refused.
    #[test]
    fn what_2_x_committed_is_refused_until_it_is_imported_and_then_replayed() {
        let path = of_2_46("import");
        let open = || SqliteDestination::open(&path, "orders", order_handler());
        let before = std::fs::read(&path).unwrap();
        assert!(matches!(open(), Err(OpenError::NoHistory(why)) if why.contains("import_2_x")));
        assert!(matches!(SqliteDestination::declare_new(&path), Err(OpenError::Refused(why)) if why.contains("import_2_x")));
        assert_eq!(SqliteDestination::import_2_x(&path, true).unwrap(), ImportedRows { operations: 2, already: false, without_its_wal: false });
        assert!(before == std::fs::read(&path).unwrap() && open().is_err(), "a dry run writes nothing");
        assert_eq!(SqliteDestination::import_2_x(&path, false).unwrap(), ImportedRows { operations: 2, already: false, without_its_wal: false });
        let once = std::fs::read(&path).unwrap();
        assert_eq!(SqliteDestination::import_2_x(&path, false).unwrap(), ImportedRows { operations: 2, already: true, without_its_wal: false });
        assert!(once == std::fs::read(&path).unwrap(), "a second import changes nothing");
        let d = open().unwrap();
        assert_eq!(d.apply(&effect("order-1", 2, b"apples")).unwrap().dedup, DedupOutcome::Replayed);
        assert!(matches!(d.apply(&effect("order-2", 2, b"plums")), Err(EffectRefusal::Conflict { .. })));
        assert_eq!(orders(&path), 2);
        assert_eq!(d.apply(&effect("order-3", 1, b"figs")).unwrap().dedup, DedupOutcome::Fresh);
        assert_eq!(orders(&path), 3);
    }

    /// **A lost or replaced database is refused, and none is made in its place**, at an open and under a destination that is open. Each refusal of `declare_new` says what
    /// stands there. Seen failing first: an empty database was made, and the operation was carried out again.
    /// **A copy made without its write-ahead log says so**: the import reads what is there, finds the last operation missing, and warns. Seen failing first: it said two of three, and
    /// nothing else.
    #[test]
    fn a_database_copied_without_its_wal_is_warned_about() {
        let path = temp("copied");
        let live = Connection::open(&path).unwrap();
        live.pragma_update(None, "journal_mode", "wal").unwrap();
        live.execute_batch(&format!("{DEDUP}; INSERT INTO effects_dedup VALUES ('a', 1, 'a#1', 1), ('b', 2, 'b#1', 2);")).unwrap();
        live.query_row("PRAGMA wal_checkpoint(TRUNCATE)", [], |_| Ok(())).unwrap();
        live.execute("INSERT INTO effects_dedup VALUES ('c', 3, 'c#1', 3)", []).unwrap();
        let copy = path.with_file_name("copy.sqlite");
        std::fs::copy(&path, &copy).unwrap();
        assert_eq!(SqliteDestination::import_2_x(&copy, true).unwrap(), ImportedRows { operations: 2, already: false, without_its_wal: true });
        // In place, its log beside it, all three are read.
        assert_eq!(SqliteDestination::import_2_x(&path, true).unwrap(), ImportedRows { operations: 3, already: false, without_its_wal: false });
    }

    #[test]
    fn a_database_that_is_gone_or_replaced_is_refused_and_not_made_anew() {
        let path = begun("gone");
        let d = SqliteDestination::open(&path, "ledger", ledger_handler()).unwrap();
        d.apply(&effect("op-1", 1, b"credit 5")).unwrap();
        std::fs::remove_file(&path).unwrap();
        assert!(d.apply(&effect("op-1", 2, b"credit 5")).is_err() && !path.exists(), "a running destination makes none");
        let open = |path: &Path| SqliteDestination::open(path, "ledger", ledger_handler()).map(|_| ()).unwrap_err().to_string();
        assert!(open(&path).contains("is not there") && !path.exists());
        // The application's, with no history of ours: refused until somebody says that there is none.
        Connection::open(&path).unwrap().execute_batch("CREATE TABLE business (x)").unwrap();
        assert!(open(&path).contains("does not say that there is none"));
        SqliteDestination::declare_new(&path).unwrap();
        SqliteDestination::open(&path, "ledger", ledger_handler()).unwrap();
        let refused = |path: &Path| SqliteDestination::declare_new(path).unwrap_err().to_string();
        assert!(refused(&path).contains("it holds a history already"));
        Connection::open(&path).unwrap().execute_batch("DROP TABLE effects_dedup").unwrap();
        assert!(open(&path).contains("has lost the table"));
        std::fs::write(&path, b"").unwrap();
        assert!(refused(&path).contains("an empty file"));
        std::fs::write(&path, vec![7; 4_096]).unwrap();
        assert!(SqliteDestination::declare_new(&path).is_err() && std::fs::read(&path).unwrap() == vec![7; 4_096]);
    }

    /// A 2.x table with a row that is none of its own is refused whole, and not marked.
    #[test]
    fn a_2_x_table_that_cannot_be_read_whole_is_not_imported() {
        let path = of_2_46("bad-row");
        Connection::open(&path).unwrap().execute("INSERT INTO effects_dedup VALUES ('order-9', 'no number', 'a', 1)", []).unwrap();
        assert!(matches!(SqliteDestination::import_2_x(&path, false), Err(OpenError::Refused(why)) if why.contains("row 3")));
        assert!(matches!(SqliteDestination::open(&path, "orders", order_handler()), Err(OpenError::NoHistory(_))));
    }
}
