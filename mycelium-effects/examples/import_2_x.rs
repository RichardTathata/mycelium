//! **Bring over which operations a 2.x release has committed in your database**, before a 3.0 node uses it. Yours to run as it is:
//!
//! ```text
//! cargo run -p mycelium-effects --example import_2_x -- orders.sqlite            # says what it would do
//! cargo run -p mycelium-effects --example import_2_x -- orders.sqlite --write    # does it
//! ```
//!
//! Without the source: `cargo install --git https://github.com/RichardTathata/mycelium --tag v3.0.0 --example import_2_x mycelium-effects`, then `import_2_x orders.sqlite`.
//!
//! Stop what uses the database, and copy it with SQLite's own backup (`sqlite3 orders.sqlite ".backup copy.sqlite"`), first. The tables of your application are not touched. With no argument it makes a small 2.x database and imports
//! that one, so that you see what it says.

use mycelium_effects::SqliteDestination;
use std::path::{Path, PathBuf};

fn main() -> Result<(), Box<dyn std::error::Error>> {
    let args: Vec<String> = std::env::args().skip(1).collect();
    let write = args.iter().any(|a| a == "--write");
    let Some(path) = args.iter().find(|a| !a.starts_with("--")).map(PathBuf::from) else {
        let path = a_database_of_2_x()?;
        import(&path, false)?;
        import(&path, true)?;
        import(&path, true)?;
        return Ok(std::fs::remove_file(path)?);
    };
    import(&path, write)
}

fn import(path: &Path, write: bool) -> Result<(), Box<dyn std::error::Error>> {
    let found = SqliteDestination::import_2_x(path, !write)?;
    println!("{}: {} committed operations read", path.display(), found.operations);
    if found.without_its_wal {
        println!(
            "WARNING: it is of SQLite's write-ahead mode and no {}-wal lies beside it. If this is a copy made while the database was in use, its last operations are missing: copy it again with \
             SQLite's backup, or with its -wal. If every connection was closed before, all is here",
            path.display()
        );
    }
    println!("{}", match (found.already, write) {
        (true, _) => "imported already; nothing was written",
        (false, true) => "imported: a 3.0 node answers each of them `Replayed`",
        (false, false) => "nothing was written; run it again with --write",
    });
    Ok(())
}

/// What 2.x leaves: its table of committed operations, beside the application's own.
fn a_database_of_2_x() -> Result<PathBuf, Box<dyn std::error::Error>> {
    let path = std::env::temp_dir().join(format!("import-2-x-{}.sqlite", std::process::id()));
    rusqlite::Connection::open(&path)?.execute_batch(
        "CREATE TABLE effects_dedup (operation_id TEXT PRIMARY KEY NOT NULL, content_hash INTEGER NOT NULL, attempt_id TEXT NOT NULL, applied_at_unix_ms INTEGER NOT NULL);
         INSERT INTO effects_dedup VALUES ('collection-4471', 1, 'collection-4471#1', 1700000000000), ('collection-5502', 2, 'collection-5502#1', 1700000060000);
         CREATE TABLE collections (operation TEXT, kilos INTEGER);",
    )?;
    Ok(path)
}
