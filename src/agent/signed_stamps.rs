//! **The highest stamp this node has signed under each of its keys**, on disk under `[persistence]`
//! (`identity/signed-stamps.jsonl`): one line a key, with its certificate record.
//!
//! A node that starts under a new key retires the old one, and the cut-off it writes must not lie below anything the old key
//! signed: a later reader drops what is stamped after it. The clock cannot say, since it may have run ahead then and be right
//! now. The certificate record is here for the same moment: the retirement carries it.
//!
//! **What is on disk is a ceiling, written ahead**: no stamp above it is signed before a higher one is on disk, so a node writes
//! the file about once in [`AHEAD_MS`], and not at each write. A clean stop writes the exact stamp. A write that fails holds up
//! nothing: the node signs, and says so in the log.

use base64::Engine as _;
use serde::{Deserialize, Serialize};
use std::path::PathBuf;
use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};
use std::sync::Arc;

use mycelium_core::hlc::pack;
use mycelium_core::tls::NodeRecord;

/// How far ahead of the stamp in hand the ceiling is written.
const AHEAD_MS: u64 = 30_000;
/// The earlier keys kept, newest first: those whose retirement is still to be written.
const EARLIER_KEPT: usize = 16;
/// After a write that failed, the next is tried this much later.
const RETRY_NS: u64 = 5_000_000_000;

#[derive(Clone, Serialize, Deserialize)]
struct Line {
    /// The key's certificate record, base64.
    record: String,
    highest: u64,
}

impl Line {
    fn new(record: &[u8], highest: u64) -> Self {
        Self { record: base64::engine::general_purpose::STANDARD.encode(record), highest }
    }

    fn record(&self) -> Option<Vec<u8>> {
        base64::engine::general_purpose::STANDARD.decode(&self.record).ok()
    }

    fn key(&self) -> Option<[u8; 32]> {
        NodeRecord::parse(&self.record()?).ok().map(|r| r.identity.key)
    }
}

pub(crate) struct SignedStamps {
    path: PathBuf,
    /// The key in use first, then the earlier ones.
    lines: std::sync::Mutex<Vec<Line>>,
    /// The highest stamp signed under the key in use, in this process.
    highest: AtomicU64,
    /// The ceiling on disk for it.
    ceiling: AtomicU64,
    /// A write of the next ceiling is under way beside the signing.
    extending: AtomicBool,
    /// No write is tried before this, monotonic ns.
    not_before: AtomicU64,
}

impl SignedStamps {
    /// Read `path`, and take up the key in use, whose certificate record is `current`. A file that does not read is said and
    /// left out: then an earlier key's cut-off is the time its retirement is written.
    pub(crate) fn open(path: PathBuf, current: &[u8]) -> Self {
        let read = match std::fs::read_to_string(&path) {
            Ok(text) => text.lines().map(serde_json::from_str::<Line>).collect::<Result<Vec<_>, _>>().map_err(|e| e.to_string()),
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => Ok(Vec::new()),
            Err(e) => Err(e.to_string()),
        };
        let held = read.unwrap_or_else(|why| {
            tracing::warn!(file = %path.display(), %why, "the highest stamps this node has signed cannot be read: a key it replaced is retired as of now");
            Vec::new()
        });
        let mut current = Line::new(current, 0);
        let key = current.key();
        let (same, mut earlier): (Vec<Line>, Vec<Line>) = held.into_iter().partition(|l| l.key() == key);
        current.highest = same.iter().map(|l| l.highest).max().unwrap_or(0);
        earlier.truncate(EARLIER_KEPT);
        let highest = current.highest;
        earlier.insert(0, current);
        Self {
            path,
            lines: std::sync::Mutex::new(earlier),
            highest: AtomicU64::new(highest),
            ceiling: AtomicU64::new(0),
            extending: AtomicBool::new(false),
            not_before: AtomicU64::new(0),
        }
    }

    /// A write stamped `stamp` is about to be signed (`NodeTls::set_signed_stamp_sink`).
    pub(crate) fn note(self: &Arc<Self>, stamp: u64) {
        self.highest.fetch_max(stamp, Ordering::AcqRel);
        let ceiling = self.ceiling.load(Ordering::Acquire);
        if stamp > ceiling {
            self.extend(stamp);
        } else if stamp.saturating_add(pack(AHEAD_MS / 2, 0)) > ceiling
            && let Ok(rt) = tokio::runtime::Handle::try_current()
            && !self.extending.swap(true, Ordering::AcqRel)
        {
            let own = Arc::clone(self);
            rt.spawn_blocking(move || {
                own.extend(stamp);
                own.extending.store(false, Ordering::Release);
            });
        }
    }

    fn extend(&self, stamp: u64) {
        if mycelium_core::sim_seam::mono_now_ns() < self.not_before.load(Ordering::Acquire) {
            return;
        }
        let mut lines = self.lock();
        let ceiling = stamp.saturating_add(pack(AHEAD_MS, 0));
        if self.ceiling.load(Ordering::Acquire) >= stamp.saturating_add(pack(AHEAD_MS / 2, 0)) {
            return;
        }
        lines[0].highest = lines[0].highest.max(ceiling);
        match self.write(&lines) {
            Ok(()) => {
                self.ceiling.fetch_max(ceiling, Ordering::AcqRel);
            }
            Err(e) => {
                self.not_before.store(mycelium_core::sim_seam::mono_now_ns().saturating_add(RETRY_NS), Ordering::Release);
                tracing::warn!(file = %self.path.display(), error = %e, "the highest stamp this node has signed cannot be written: if its key is replaced after a crash, the cut-off is the time of the retirement");
            }
        }
    }

    /// The key in use is `record`'s from now on. The one before it stays, with the highest stamp it signed, until its
    /// retirement is known to be kept ([`Self::settled`]).
    pub(crate) fn rotated(&self, record: &[u8]) {
        let mut lines = self.lock();
        lines[0].highest = self.highest.load(Ordering::Acquire);
        lines.insert(0, Line::new(record, 0));
        lines.truncate(EARLIER_KEPT + 1);
        self.ceiling.store(0, Ordering::Release);
        self.write_or_say(&lines);
    }

    /// The earlier keys' certificate records, and the highest stamp each signed.
    pub(crate) fn earlier(&self) -> Vec<(Vec<u8>, u64)> {
        self.lock().iter().skip(1).filter_map(|l| Some((l.record()?, l.highest))).collect()
    }

    pub(crate) fn highest_of(&self, key: &[u8; 32]) -> Option<u64> {
        self.lock().iter().skip(1).find(|l| l.key().as_ref() == Some(key)).map(|l| l.highest).filter(|h| *h > 0)
    }

    /// Forget the earlier keys `ended` says are retired already. Called at a start, for what an earlier process wrote.
    pub(crate) fn settled(&self, ended: impl Fn(&[u8; 32]) -> bool) {
        let mut lines = self.lock();
        let before = lines.len();
        let current = lines.remove(0);
        lines.retain(|l| l.key().is_some_and(|k| !ended(&k)));
        lines.insert(0, current);
        if lines.len() != before {
            self.write_or_say(&lines);
        }
    }

    /// At a clean stop: the stamp itself in place of the ceiling.
    pub(crate) fn close(&self) {
        let mut lines = self.lock();
        lines[0].highest = self.highest.load(Ordering::Acquire);
        self.ceiling.store(0, Ordering::Release);
        self.write_or_say(&lines);
    }

    fn lock(&self) -> std::sync::MutexGuard<'_, Vec<Line>> {
        self.lines.lock().unwrap_or_else(std::sync::PoisonError::into_inner)
    }

    fn write_or_say(&self, lines: &[Line]) {
        if let Err(e) = self.write(lines) {
            tracing::warn!(file = %self.path.display(), error = %e, "the highest stamps this node has signed cannot be written");
        }
    }

    fn write(&self, lines: &[Line]) -> std::io::Result<()> {
        let mut text = String::new();
        for line in lines {
            text.push_str(&serde_json::to_string(line)?);
            text.push('\n');
        }
        super::journal::replace_file(&self.path, text.as_bytes())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn record(seed: u8) -> ([u8; 32], Vec<u8>) {
        let dir = std::env::temp_dir().join(format!("myc-stamps-{seed}-{}", fastrand::u64(..)));
        crate::mint_ca(&dir).unwrap();
        let key = ed25519_dalek::SigningKey::from_bytes(&[seed; 32]).verifying_key().to_bytes();
        let record = crate::test_util::certified(&dir, &"127.0.0.1:9000".parse().unwrap(), key);
        let _ = std::fs::remove_dir_all(&dir);
        (key, record)
    }

    /// The file's ceiling is never below a stamp that was signed, and is written far less often than stamps are.
    #[test]
    fn the_ceiling_on_disk_is_never_below_a_signed_stamp() {
        let dir = std::env::temp_dir().join(format!("myc-stamps-{}", fastrand::u64(..)));
        let path = dir.join("signed-stamps.jsonl");
        let (key, first) = record(1);
        let stamps = Arc::new(SignedStamps::open(path.clone(), &first));
        let mut written = std::collections::HashSet::new();
        for ms in (1_000..200_000).step_by(100) {
            stamps.note(pack(ms, 3));
            let text = std::fs::read_to_string(&path).unwrap();
            let line: Line = serde_json::from_str(text.lines().next().unwrap()).unwrap();
            assert!(line.highest >= pack(ms, 3), "BELOW: {ms} ms signed, {} on disk", mycelium_core::hlc::physical_ms(line.highest));
            written.insert(line.highest);
        }
        assert!(written.len() <= 8, "written {} times for 1990 stamps", written.len());
        // Stopped without a word, started under another key: the ceiling stands in for the stamp.
        let (_, second) = record(2);
        let next = SignedStamps::open(path.clone(), &second);
        let ceiling = next.highest_of(&key).unwrap();
        assert!(ceiling >= pack(199_900, 3) && ceiling <= pack(199_900 + AHEAD_MS, 3));
        // Stopped cleanly: the stamp itself.
        stamps.close();
        assert_eq!(SignedStamps::open(path.clone(), &second).highest_of(&key), Some(pack(199_900, 3)));
        assert_eq!(SignedStamps::open(path, &first).highest_of(&key), None, "the key in use is no earlier key");
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn a_file_that_does_not_read_is_no_reason_to_stop() {
        let dir = std::env::temp_dir().join(format!("myc-stamps-{}", fastrand::u64(..)));
        std::fs::create_dir_all(&dir).unwrap();
        let path = dir.join("signed-stamps.jsonl");
        std::fs::write(&path, "not a line\n").unwrap();
        let stamps = Arc::new(SignedStamps::open(path, &record(3).1));
        assert!(stamps.earlier().is_empty());
        stamps.note(pack(5, 0));
        let _ = std::fs::remove_dir_all(&dir);
    }
}
