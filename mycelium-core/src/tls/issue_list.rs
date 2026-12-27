//! **The issue list**, `issued.jsonl` beside the CA's key: a line for each key the CA has certified, under which name, and
//! when it was first certified. It is how the CA's host knows that a key it is asked to certify again is an old one: a
//! certificate made again keeps the key's **first** issue, which is what ranks a name's keys.
//!
//! One JSON object to a line, appended, never rewritten. No private byte is in it. Of two lines for one key and name the later
//! one holds: that is how a date taken from a wrong clock is put right. A line cut short at the end of the file (a crash while it
//! was written) is passed over; any other line that cannot be read refuses the file. A key the CA revokes gets one more line,
//! which says so, so the file is also the record of what was revoked, when and why.
//!
//! Whoever issues holds the list (`Held`) from reading it to adding to it, so two issues at one time are dated one after the
//! other. No wait for it is without an end (`Asks`).

use serde::{Deserialize, Serialize};
use std::io::Write;
use std::path::{Path, PathBuf};

/// The list's file, in the CA's directory.
pub const ISSUE_LIST_FILE: &str = "issued.jsonl";
/// The file beside it that is locked while the list is held. Empty, and left in place.
pub const ISSUE_LOCK_FILE: &str = "issued.lock";

/// A certified key.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[non_exhaustive]
pub struct Issued {
    /// `node:{ip}:{port}`, `token:{issuer}/{name}` or `consent:{issuer}/{name}`.
    pub name: String,
    /// The key's id, 64 hex digits (`docs/reference/signatures.md`): the pair's for a node.
    pub key_id: String,
    /// When the CA first certified this key for this name, ms since the epoch.
    pub first_issued_ms: u64,
    /// When that certificate ends, ms since the epoch.
    pub not_after_ms: u64,
    /// A node's key: its Ed25519 half, 64 hex digits, which is what a revocation names.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub ed25519: Option<String>,
    /// The CA revoked the key: it is certified no more, under any date.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub revoked: Option<Revoked>,
}

/// The CA's revocation of a listed key.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[non_exhaustive]
pub struct Revoked {
    /// When it was made, ms since the epoch.
    pub at_ms: u64,
    /// `retired` or `stolen`.
    pub as_what: String,
    /// The last moment the key may have signed, ms since the epoch.
    pub cut_off_ms: u64,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub reason: Option<String>,
}

impl Revoked {
    pub(crate) fn new(at_ms: u64, as_what: &str, cut_off_ms: u64, reason: Option<String>) -> Self {
        Self { at_ms, as_what: as_what.into(), cut_off_ms, reason }
    }
}

impl Issued {
    pub(crate) fn new(name: String, key_id: String, first_issued_ms: u64, not_after_ms: u64) -> Self {
        Self { name, key_id, first_issued_ms, not_after_ms, ed25519: None, revoked: None }
    }
}

/// Who asks for the list: how long it waits while another process holds it, and what it does then.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum Asks {
    /// A command: 30 s, as for the CA's own lock, and then it is refused.
    Command,
    /// A node that starts and signs for itself: 5 s, and then it goes on without the list.
    Start,
    /// A node that runs, at a rotation: not at all, and it goes on without the list.
    Rotation,
}

impl Asks {
    /// Steps of 100 ms.
    fn steps(self) -> u32 {
        let steps = match self {
            Self::Command => 300,
            Self::Start => 50,
            Self::Rotation => 0,
        };
        #[cfg(test)]
        let steps = steps.min(MOST_STEPS.get());
        steps
    }
}

#[cfg(test)]
thread_local! {
    /// The steps this thread has waited.
    pub(crate) static WAITED: std::cell::Cell<u32> = const { std::cell::Cell::new(0) };
    /// The most steps this thread waits: lowered by the test of the wait itself, so that it need not take 30 s.
    pub(crate) static MOST_STEPS: std::cell::Cell<u32> = const { std::cell::Cell::new(u32::MAX) };
}

/// The list, and nobody else's to read or add to until this is dropped.
pub(crate) struct Held {
    dir: PathBuf,
    pub(crate) list: Vec<Issued>,
    _lock: Option<std::fs::File>,
    /// Another process holds the list, so nothing may be added to it here.
    busy: bool,
}

impl Held {
    /// Take the list in `ca_dir`, waiting for it as `asks` may, and read it. A node runs all the same when its directory
    /// cannot be written to, or another process keeps the list.
    pub(crate) fn wait(ca_dir: &Path, asks: Asks) -> Result<Self, String> {
        let path = ca_dir.join(ISSUE_LOCK_FILE);
        let (lock, busy) = match lock(&path, asks) {
            Ok(Some(f)) => (Some(f), false),
            Ok(None) if asks == Asks::Command => {
                return Err(format!(
                    "another process has held {path:?} for {} s, so nothing was issued. It is another `mycelium tls` command or a \
                     node starting in this directory: see what it waits for, or stop it, and issue again. The lock ends with the \
                     process; removing the file does not free it", asks.steps() / 10
                ));
            }
            Ok(None) => {
                tracing::warn!("TLS: another process holds {path:?}: this node goes on, and puts its key on the CA's issue list at its next start");
                (None, true)
            }
            Err(e) if asks == Asks::Command => return Err(format!("{path:?} cannot be locked: {e}")),
            Err(_) => (None, false),
        };
        Ok(Self { dir: ca_dir.to_path_buf(), list: read(ca_dir).map_err(|why| unreadable(ca_dir, &why))?, _lock: lock, busy })
    }

    pub(crate) fn path(&self) -> PathBuf {
        self.dir.join(ISSUE_LIST_FILE)
    }

    /// Add a line, on disk before this returns. What a crash left of a line is dropped first, so the lines after it can be
    /// read; a last line that is whole and lacks only its end is kept.
    pub(crate) fn append(&mut self, issued: Issued) -> std::io::Result<()> {
        if self.busy {
            return Err(std::io::Error::other("another process holds it"));
        }
        let mut file = private(std::fs::OpenOptions::new().append(true).read(true).create(true)).open(self.path())?;
        let mut held = Vec::new();
        std::io::Read::read_to_end(&mut file, &mut held)?;
        let end = held.iter().rposition(|c| *c == b'\n').map_or(0, |i| i + 1);
        let mut line = String::new();
        if end < held.len() {
            if serde_json::from_slice::<Issued>(&held[end..]).is_ok() {
                line.push('\n');
            } else {
                tracing::warn!("{:?}: its last line was cut short, by a crash while it was written, and is dropped", self.path());
                file.set_len(end as u64)?;
            }
        }
        line.push_str(&serde_json::to_string(&issued).map_err(std::io::Error::other)?);
        line.push('\n');
        file.write_all(line.as_bytes())?;
        file.sync_all()?;
        self.list.retain(|i| (&i.name, &i.key_id) != (&issued.name, &issued.key_id));
        self.list.push(issued);
        Ok(())
    }
}

/// The lock on `path`, or `None` when another process kept it for all the steps `asks` waits.
fn lock(path: &Path, asks: Asks) -> std::io::Result<Option<std::fs::File>> {
    let file = private(std::fs::OpenOptions::new().write(true).create(true).truncate(false)).open(path)?;
    for step in 0..=asks.steps() {
        match file.try_lock() {
            Ok(()) => return Ok(Some(file)),
            Err(std::fs::TryLockError::WouldBlock) => {}
            Err(std::fs::TryLockError::Error(e)) => return Err(e),
        }
        if step == asks.steps() {
            break;
        }
        if step == 0 {
            tracing::warn!("TLS: another process holds {path:?}: waiting for it, {} s at most", asks.steps() / 10);
        }
        #[cfg(test)]
        WAITED.set(WAITED.get() + 1);
        std::thread::sleep(std::time::Duration::from_millis(100));
    }
    Ok(None)
}

/// Why a list that cannot be read refuses, and what to do.
pub(crate) fn unreadable(ca_dir: &Path, why: &str) -> String {
    format!("the CA's issue list {:?} is refused: {why}. Put a whole copy back: it says which keys were replaced", ca_dir.join(ISSUE_LIST_FILE))
}

fn private(options: &mut std::fs::OpenOptions) -> &mut std::fs::OpenOptions {
    #[cfg(unix)]
    std::os::unix::fs::OpenOptionsExt::mode(options, 0o600);
    options
}

/// Every key of the list in `ca_dir`; none when there is no list.
pub fn read(ca_dir: &Path) -> Result<Vec<Issued>, String> {
    let text = match std::fs::read_to_string(ca_dir.join(ISSUE_LIST_FILE)) {
        Ok(t) => t,
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => return Ok(Vec::new()),
        Err(e) => return Err(format!("it cannot be read: {e}")),
    };
    parse(&text)
}

/// [`read`], over the file's text.
pub fn parse(text: &str) -> Result<Vec<Issued>, String> {
    let mut out: Vec<Issued> = Vec::new();
    let cut_short = |n: usize| !text.ends_with('\n') && n + 1 == text.lines().count();
    for (n, line) in text.lines().enumerate().filter(|(_, l)| !l.trim().is_empty()) {
        match serde_json::from_str::<Issued>(line) {
            Ok(issued) => {
                out.retain(|i| (&i.name, &i.key_id) != (&issued.name, &issued.key_id));
                out.push(issued);
            }
            Err(_) if cut_short(n) => {}
            Err(e) => return Err(format!("line {} is not an issued key: {e}", n + 1)),
        }
    }
    Ok(out)
}

/// The key that replaced `name`'s key first issued at `first_issued_ms`: a later first issue for the same name.
pub fn replaced_by<'a>(list: &'a [Issued], name: &str, first_issued_ms: u64) -> Option<&'a Issued> {
    list.iter().filter(|i| i.name == name && i.first_issued_ms > first_issued_ms).max_by_key(|i| i.first_issued_ms)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn issued(name: &str, key: &str, at: u64) -> Issued {
        Issued::new(name.into(), key.into(), at, 9)
    }

    #[test]
    fn a_line_cut_short_is_dropped_and_any_other_bad_line_refuses_the_list() {
        let dir = std::env::temp_dir().join(format!("myc-issue-list-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        assert_eq!(read(&dir), Ok(vec![]), "no list");
        let (a, b) = (issued("node:10.0.0.7:7946", "aa", 1), issued("token:fleet/svc", "bb", 2));
        let append = |i: &Issued| Held::wait(&dir, Asks::Command).unwrap().append(i.clone()).unwrap();
        append(&a);
        let path = dir.join(ISSUE_LIST_FILE);
        let whole = std::fs::read_to_string(&path).unwrap();
        assert_eq!(whole, "{\"name\":\"node:10.0.0.7:7946\",\"key_id\":\"aa\",\"first_issued_ms\":1,\"not_after_ms\":9}\n", "the format");
        std::fs::write(&path, format!("{whole}{}", &whole[..20])).unwrap();
        assert_eq!(read(&dir), Ok(vec![a.clone()]), "a crash cut the second line short");
        append(&b);
        assert_eq!(read(&dir), Ok(vec![a.clone(), b.clone()]));
        // Whole, and only its end missing: a line like any other, read and kept.
        let both = std::fs::read_to_string(&path).unwrap();
        std::fs::write(&path, both.trim_end()).unwrap();
        assert_eq!(read(&dir), Ok(vec![a.clone(), b.clone()]), "LOST: the last line, for want of its end");
        let c = issued("token:fleet/other", "cc", 3);
        append(&c);
        assert_eq!(read(&dir), Ok(vec![a.clone(), b.clone(), c.clone()]));
        // The later line for a key holds.
        append(&issued(&a.name, &a.key_id, 7));
        assert_eq!(read(&dir), Ok(vec![b, c, issued(&a.name, &a.key_id, 7)]));
        std::fs::write(&path, format!("{}\n{whole}", &whole[..20])).unwrap();
        assert!(read(&dir).unwrap_err().contains("line 1"));
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn a_key_is_replaced_by_a_later_first_issue_for_the_same_name_alone() {
        let list = [issued("n", "aa", 1), issued("n", "bb", 5), issued("m", "cc", 9)];
        assert_eq!(replaced_by(&list, "n", 1).map(|i| i.key_id.as_str()), Some("bb"));
        assert_eq!(replaced_by(&list, "n", 5), None);
    }
}
