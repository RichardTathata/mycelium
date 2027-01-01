//! The log: what a store writes down before it holds it, so that it can be opened again.
//!
//! # The files
//!
//! A log is a directory with one owner at a time. It holds `log-<16 hex digits>`, numbered upwards. A file begins with a
//! [head](Head) that names its format, the fleet, the store and its own number, and says whether it holds everything the
//! files before it held (a **base**). Reading starts at the newest base and goes on through later files. This version
//! writes one file at a time, always a base; the format allows for more.
//!
//! # A record
//!
//! `[length][checksum of the body][checksum of the two before it and of the place][body][zeros to a multiple of 8]`. The
//! place is the fleet, the store, the file's number and the offset. So a damaged length is seen as damage and not as the
//! end of the file, and a record holds nowhere but where it was written: not in another fleet's file, nor in a block that a
//! disk put in the wrong place.
//!
//! A record says that an item stands live at a hop, or that a run of ids is done. Replay is [`Ledger::apply`], which holds
//! the larger value, so the order of records does not matter.
//!
//! # A crash, or damage
//!
//! After each [sync](Log::sync) the log writes a mark: *all before this offset is on the disk*. When it is opened:
//!
//! - **damage after the last mark is what a crash leaves.** It is cut and reported ([`Cut`]), and every whole record behind it
//!   is taken. The mark itself is on the disk only with the next sync, except in a file that a rewrite or an opening made, so
//!   a fault of the disk in the last synced records may look like this.
//! - **damage before it is a fault**, of the disk or of a hand. Every record whose checksums hold is taken, the file is kept
//!   beside the new one as `damaged-…`, and the store is told that its history is [incomplete](History::Incomplete), until
//!   [`Log::made_whole`]. That is remembered through restarts.
//!
//! # A refused write
//!
//! A record that cannot be written whole is taken back, and the append answers an error. If it cannot be taken back, or a
//! sync fails, nobody knows what the disk holds: every append is refused until a [rewrite](Log::rewrite) has made a new file.

use super::crc::crc32c;
use super::disk::{Disk, DiskFile, RealDisk};
use super::{Applied, Body, Change, Fingerprint, ItemId, ItemRef, LARGEST_BODY, Ledger, Run};
use parking_lot::{Condvar, Mutex};
use std::collections::BTreeMap;
use std::io;
use std::ops::Range;
use std::path::PathBuf;
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, AtomicU8, AtomicU64, Ordering::Relaxed};

const MAGIC: &[u8; 8] = b"MYCELIUM";
const FILE_IS: &[u8; 4] = b"ILOG";
const FORMAT: u16 = 1;
const HEAD: usize = 112;
/// Length, body checksum, head checksum.
const FRAME: usize = 12;
/// The most a body may take: an item's, and what goes before its content.
const LARGEST_RECORD: usize = LARGEST_BODY + 1024;
/// Read, and copied by a rewrite, at once.
const WINDOW: usize = 1024 * 1024;
/// A rewrite that has no more than this left to copy does not try to come closer.
const NEAR: u64 = 256 * 1024;
/// The most that a rewrite copies while appends wait.
const LAST_COPY: u64 = 8 * 1024 * 1024;
/// No rewrite for less than this.
const SMALL: u64 = 4 * 1024 * 1024;

const LIVE: u8 = 1;
const DONE: u8 = 2;
const MARK: u8 = 3;
const WHOLE: u8 = 4;

/// Holds everything that files with lower numbers held.
const BASE: u32 = 1;
/// Written from what could be read of damaged files.
const INCOMPLETE: u32 = 2;

/// A length does not fit its field, or an item is larger than one may be.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct TooLong {
    pub bytes: usize,
    pub most: usize,
}

impl std::fmt::Display for TooLong {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        write!(f, "{} bytes where at most {} fit", self.bytes, self.most)
    }
}

impl std::error::Error for TooLong {}

/// A [`Body`] that can be written down.
pub trait Stored: Body {
    /// Write the content behind what `out` holds, with [`put_part`] for each part of it.
    fn encode(&self, out: &mut Vec<u8>) -> Result<(), TooLong>;
    /// Read it back: all of `bytes`, whose checksum held. `print` is the fingerprint it had, to be kept and not computed.
    fn decode(bytes: &[u8], print: Fingerprint) -> Option<Self>;
}

/// A part of a content behind its length, in 32 bits. The length is never cut to fit.
pub fn put_part(out: &mut Vec<u8>, part: &[u8]) -> Result<(), TooLong> {
    let len = u32::try_from(part.len()).map_err(|_| TooLong { bytes: part.len(), most: u32::MAX as usize })?;
    out.extend_from_slice(&len.to_le_bytes());
    out.extend_from_slice(part);
    Ok(())
}

/// Take the next part off `bytes`. `None` if they do not hold one.
pub fn take_part<'a>(bytes: &mut &'a [u8]) -> Option<&'a [u8]> {
    let len = usize::try_from(u32::from_le_bytes(*bytes.first_chunk()?)).ok()?;
    let part = bytes.get(4..4usize.checked_add(len)?)?;
    *bytes = &bytes[4 + len..];
    Some(part)
}

/// Where a log is and whose.
#[derive(Clone, Debug)]
#[non_exhaustive]
pub struct LogConfig {
    /// The log's own directory. Made if it is missing, and closed with all that is in it to every other user (`0700`, `0600`): do not
    /// keep other files there.
    pub dir: PathBuf,
    /// What is stored, `tuple/orders` say. A log of another store is refused.
    pub store: String,
    /// The fleet's 32 bytes. A log of another fleet is refused, and so is one without a fleet where this is set, or with one
    /// where it is not.
    pub fleet: Option<[u8; 32]>,
}

impl LogConfig {
    pub fn new(dir: impl Into<PathBuf>, store: impl Into<String>) -> LogConfig {
        LogConfig { dir: dir.into(), store: store.into(), fleet: None }
    }
}

/// Why a log was not opened, or a change not written. Nothing on the disk was changed by a refusal to open.
#[derive(Debug)]
#[non_exhaustive]
pub enum LogError {
    /// A log that Mycelium 2.x wrote.
    From2x { path: PathBuf, of: &'static str },
    /// Something else is there.
    NotALog { path: PathBuf },
    /// The folder has no log and is not empty: `found` is in it.
    HoldsOthers { path: PathBuf, found: String },
    /// Written by a later version.
    Newer { path: PathBuf, format: u16 },
    OtherFleet { path: PathBuf, theirs: Option<[u8; 32]>, ours: Option<[u8; 32]> },
    OtherStore { path: PathBuf },
    /// Another store, in this process or another, has it open.
    InUse { path: PathBuf },
    /// A record that is whole and that this version cannot read.
    Unreadable { path: PathBuf, at: u64 },
    TooLong(TooLong),
    /// Appends are refused since the failure named here, until a rewrite.
    Refusing(Refused),
    /// A rewrite read less than was written: the file was damaged under it. It is left as it is; opened again, the log
    /// takes what can be read and knows that its history is incomplete.
    Damaged { path: PathBuf },
    /// A rewrite is under way, or gave up because appends came faster than it could copy.
    Busy,
    Io { doing: &'static str, path: PathBuf, error: io::Error },
}

impl std::fmt::Display for LogError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        let fleet = |id: &Option<[u8; 32]>| id.map_or("no fleet".into(), |b| b.iter().map(|b| format!("{b:02x}")).collect::<String>());
        match self {
            LogError::From2x { path, of } => write!(
                f,
                "{} is a {of} log of Mycelium 2.x, which this version does not read. Finish its work with a 2.x release, then move \
                 the file aside or give the store another path. It was not changed",
                path.display()
            ),
            LogError::NotALog { path } => write!(f, "{} is not an item log; it was not changed", path.display()),
            LogError::HoldsOthers { path, found } => write!(f, "{} holds other files and no item log ({found}); nothing was changed. Give the store a folder of its own", path.display()),
            LogError::Newer { path, format } => write!(f, "{} has format {format}, and this version reads {FORMAT}; it was not changed", path.display()),
            LogError::OtherFleet { path, theirs, ours } => {
                write!(f, "{} was written in {}, and this node is in {}; it was not changed", path.display(), fleet(theirs), fleet(ours))?;
                if theirs.is_none() {
                    // the node has been given a fleet since: the same store, and no way to know that
                    f.write_str(". If it is this store's, from before the node was in a fleet: move its directory aside and let the store fill from its mirrors, or start without the fleet as before and drain it first")?;
                }
                Ok(())
            }
            LogError::OtherStore { path } => write!(f, "{} is the log of another store; it was not changed", path.display()),
            LogError::InUse { path } => write!(f, "{} is open in another store or process", path.display()),
            LogError::Unreadable { path, at } => {
                write!(f, "{} holds a whole record at byte {at} that this version cannot read; it was not changed", path.display())
            }
            LogError::TooLong(e) => write!(f, "too long to be written: {e}"),
            LogError::Refusing(why) => write!(f, "the log refuses changes until it is rewritten: {why}"),
            LogError::Damaged { path } => write!(f, "{} was damaged while it was open; it was not rewritten", path.display()),
            LogError::Busy => f.write_str("the log is being rewritten, or changes came faster than it could be"),
            LogError::Io { doing, path, error } => write!(f, "{doing} {}: {error}", path.display()),
        }
    }
}

impl std::error::Error for LogError {
    fn source(&self) -> Option<&(dyn std::error::Error + 'static)> {
        match self {
            LogError::Io { error, .. } => Some(error),
            LogError::TooLong(e) => Some(e),
            _ => None,
        }
    }
}

impl From<TooLong> for LogError {
    fn from(e: TooLong) -> Self {
        LogError::TooLong(e)
    }
}

/// How much of its earlier life a store has again.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum History {
    /// None: no log was there, or one that never held anything.
    New,
    /// All that was synced, and what a crash left of the rest.
    Whole,
    /// Damage took some of it. Another store may know more.
    Incomplete,
}

/// Why a log takes no changes until it is rewritten.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
#[repr(u8)]
#[non_exhaustive]
pub enum Refused {
    /// A write failed, and what of it is in the file could not be taken back.
    Write = 1,
    /// A sync failed: what is on the disk is not known.
    Sync,
    /// A rewritten log could not be given its name, or it has it and the system does not know.
    Rename,
    /// A rewritten log has its name, and that may not outlive a power loss.
    Name,
}

impl std::fmt::Display for Refused {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str(match self {
            Refused::Write => "a write failed and could not be taken back",
            Refused::Sync => "a sync failed",
            Refused::Rename => "a rewritten log could not be given its name",
            Refused::Name => "the name of a rewritten log could not be synced",
        })
    }
}

/// What a crash left behind the last mark that is not whole. Whole records behind it are taken: they say what is true, and
/// that nothing more was lost is not sure.
///
/// **It cannot be told from a disk's fault in the same place:** what was written after the last mark, and that mark, which the
/// next sync covers. So this is worth an operator's look when no crash is known of.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
#[non_exhaustive]
pub struct Cut {
    /// Bytes that are no whole record.
    pub bytes: u64,
    /// Whole records behind the first of them, that were taken.
    pub records: u64,
}

/// A log that was opened, and what it held.
#[non_exhaustive]
pub struct Opened<B> {
    pub log: Log,
    pub ledger: Ledger<B>,
    pub history: History,
    pub cut: Option<Cut>,
    /// Damaged files, under the names they were kept as.
    pub kept: Vec<PathBuf>,
    /// While the history is incomplete: the name of the newest damaged file, also of an earlier life's.
    pub lost_with: Option<String>,
}

impl<B> std::fmt::Debug for Opened<B> {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("Opened").field("history", &self.history).field("cut", &self.cut).field("kept", &self.kept).finish_non_exhaustive()
    }
}

/// The first bytes of a file.
///
/// `MYCELIUM`, what the file is (4), format (2), the head's length (2), flags (4), padding (4), the file's number (8), the
/// fleet (32, zeros for none), the store (16), the first and last number of files kept aside when this one was made (16),
/// padding (12), and a checksum of all of that.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
struct Head {
    flags: u32,
    number: u64,
    aside: Option<(u64, u64)>,
}

/// Whose records a file may hold: goes into every checksum.
#[derive(Clone, Copy)]
struct Owner {
    fleet: Option<[u8; 32]>,
    store: [u8; 16],
}

impl Owner {
    fn fleet(&self) -> [u8; 32] {
        self.fleet.unwrap_or_default()
    }

    fn head(&self, h: &Head) -> [u8; HEAD] {
        let mut b = [0; HEAD];
        b[..8].copy_from_slice(MAGIC);
        b[8..12].copy_from_slice(FILE_IS);
        b[12..14].copy_from_slice(&FORMAT.to_le_bytes());
        b[14..16].copy_from_slice(&(HEAD as u16).to_le_bytes());
        b[16..20].copy_from_slice(&h.flags.to_le_bytes());
        b[24..32].copy_from_slice(&h.number.to_le_bytes());
        b[32..64].copy_from_slice(&self.fleet());
        b[64..80].copy_from_slice(&self.store);
        if let Some((a, z)) = h.aside {
            b[80..88].copy_from_slice(&a.to_le_bytes());
            b[88..96].copy_from_slice(&z.to_le_bytes());
        }
        let sum = crc32c(&[&b[..HEAD - 4]]);
        b[HEAD - 4..].copy_from_slice(&sum.to_le_bytes());
        b
    }

    /// `Ok(None)`: damaged.
    fn read_head(&self, b: &[u8; HEAD], number: u64, path: PathBuf) -> Result<Option<Head>, LogError> {
        let u64_at = |i: usize| u64::from_le_bytes(std::array::from_fn(|k| b[i + k]));
        if crc32c(&[&b[..HEAD - 4]]).to_le_bytes() != b[HEAD - 4..] {
            // A later version may have another head, and says so where every version does.
            let format = u16::from_le_bytes([b[12], b[13]]);
            let later = b[..8] == *MAGIC && b[8..12] == *FILE_IS && format > FORMAT && u16::from_le_bytes([b[14], b[15]]) as usize != HEAD;
            return if later { Err(LogError::Newer { path, format }) } else { Ok(None) };
        }
        if b[..8] != *MAGIC || b[8..12] != *FILE_IS {
            return Err(LogError::NotALog { path });
        }
        let format = u16::from_le_bytes([b[12], b[13]]);
        if format != FORMAT {
            return Err(LogError::Newer { path, format });
        }
        let fleet: [u8; 32] = std::array::from_fn(|k| b[32 + k]);
        if fleet != self.fleet() {
            return Err(LogError::OtherFleet { path, theirs: (fleet != [0; 32]).then_some(fleet), ours: self.fleet });
        }
        if b[64..80] != self.store {
            return Err(LogError::OtherStore { path });
        }
        if u64_at(24) != number {
            return Ok(None); // renamed by a hand: its records are of another place
        }
        let aside = (u64_at(80), u64_at(88));
        Ok(Some(Head { flags: u32::from_le_bytes([b[16], b[17], b[18], b[19]]), number, aside: (aside != (0, 0)).then_some(aside) }))
    }

    /// The checksum of a record's head: its length and its body's checksum, in this place.
    fn seal(&self, number: u64, at: u64, len: u32, body: u32) -> u32 {
        crc32c(&[&self.fleet(), &self.store, &number.to_le_bytes(), &at.to_le_bytes(), &len.to_le_bytes(), &body.to_le_bytes()])
    }
}

/// Bodies, framed but for the checksum that depends on where they will be.
#[derive(Default)]
struct Frames {
    bytes: Vec<u8>,
    starts: Vec<usize>,
}

fn framed(len: usize) -> usize {
    (FRAME + len).next_multiple_of(8)
}

impl Frames {
    fn add(&mut self, body: impl FnOnce(&mut Vec<u8>) -> Result<(), TooLong>) -> Result<(), TooLong> {
        let start = self.bytes.len();
        self.bytes.resize(start + FRAME, 0);
        let written = body(&mut self.bytes);
        let len = self.bytes.len() - start - FRAME;
        if written.is_err() || len > LARGEST_RECORD {
            self.bytes.truncate(start);
            return Err(written.err().unwrap_or(TooLong { bytes: len, most: LARGEST_RECORD }));
        }
        let sum = crc32c(&[&self.bytes[start + FRAME..]]);
        self.bytes[start..start + 4].copy_from_slice(&(len as u32).to_le_bytes());
        self.bytes[start + 4..start + 8].copy_from_slice(&sum.to_le_bytes());
        self.bytes.resize(start + framed(len), 0);
        self.starts.push(start);
        Ok(())
    }

    fn change<B: Stored>(&mut self, change: &Change<B>) -> Result<(), TooLong> {
        self.add(|out| match change {
            Change::Live { at, body } => {
                out.push(LIVE);
                out.extend_from_slice(&at.id.to_u128().to_le_bytes());
                out.extend_from_slice(&at.hop.to_le_bytes());
                out.extend_from_slice(&body.fingerprint().0);
                body.encode(out)
            }
            Change::Done(run) => {
                out.push(DONE);
                out.extend_from_slice(&run.first().to_u128().to_le_bytes());
                out.extend_from_slice(&run.count().to_le_bytes());
                out.extend_from_slice(&run.hop().to_le_bytes());
                Ok(())
            }
        })
    }

    fn mark(&mut self, synced: u64) {
        let _ = self.add(|out| {
            out.push(MARK);
            out.extend_from_slice(&synced.to_le_bytes());
            Ok(())
        });
    }

    fn seal(&mut self, owner: &Owner, number: u64, at: u64) {
        for start in &self.starts {
            let head = &mut self.bytes[*start..*start + FRAME];
            let word = |i: usize| u32::from_le_bytes([head[i], head[i + 1], head[i + 2], head[i + 3]]);
            let sum = owner.seal(number, at + *start as u64, word(0), word(4));
            head[8..].copy_from_slice(&sum.to_le_bytes());
        }
    }
}

/// A body as it was written.
enum Record<'a> {
    Live { at: ItemRef, print: Fingerprint, content: &'a [u8] },
    Done(Run),
    Mark(u64),
    Whole,
}

/// How far into a LIVE body its content begins.
const CONTENT: usize = 1 + 16 + 4 + 16;

fn read_record(body: &[u8]) -> Option<Record<'_>> {
    let (kind, rest) = body.split_first()?;
    match *kind {
        LIVE => {
            let id = ItemId::from_u128(u128::from_le_bytes(*rest.first_chunk()?))?;
            let hop = u32::from_le_bytes(*rest.get(16..)?.first_chunk()?);
            let print = Fingerprint(*rest.get(20..)?.first_chunk()?);
            Some(Record::Live { at: ItemRef { id, hop }, print, content: &rest[36..] })
        }
        DONE if rest.len() == 24 => {
            let first = ItemId::from_u128(u128::from_le_bytes(*rest.first_chunk()?))?;
            Some(Record::Done(Run::new(first, u32::from_le_bytes(*rest[16..].first_chunk()?), u32::from_le_bytes(*rest[20..].first_chunk()?))?))
        }
        MARK if rest.len() == 8 => Some(Record::Mark(u64::from_le_bytes(*rest.first_chunk()?))),
        WHOLE if rest.is_empty() => Some(Record::Whole),
        _ => None,
    }
}

/// Reads a file in pieces.
struct Reader<'a> {
    file: &'a dyn DiskFile,
    end: u64,
    at: u64,
    held: Vec<u8>,
}

impl Reader<'_> {
    /// `len` bytes from `at`, which the file has.
    fn get(&mut self, at: u64, len: usize) -> io::Result<&[u8]> {
        if at < self.at || at + len as u64 > self.at + self.held.len() as u64 {
            self.held.resize(len.max(WINDOW).min((self.end - at) as usize), 0);
            self.at = at;
            if let Err(e) = self.file.read(at, &mut self.held) {
                self.held.clear();
                return Err(e);
            }
        }
        let from = (at - self.at) as usize;
        Ok(&self.held[from..from + len])
    }
}

/// What a walk over a file found.
#[derive(Debug, Default)]
struct Walk {
    /// Where bytes begin that are no whole record.
    bad: Option<u64>,
    /// Whole records behind that, and where they are.
    behind: Vec<Range<u64>>,
    /// The highest offset a mark calls synced.
    synced: u64,
    whole: bool,
}

/// A file to read, and what its records are bound to.
struct Source<'a> {
    file: &'a dyn DiskFile,
    owner: Owner,
    number: u64,
    path: PathBuf,
}

/// Given a whole record, with the place of its body.
type Each<'e> = dyn FnMut(Record<'_>, Range<u64>) -> Result<(), LogError> + 'e;

/// Walk the records in `places` of a file. `each` is given every whole one up to the first damage.
fn walk(source: &Source<'_>, places: Range<u64>, each: &mut Each<'_>) -> Result<Walk, LogError> {
    let Source { file, owner, number, path } = source;
    let (number, end) = (*number, places.end);
    let mut read = Reader { file: *file, end, at: 0, held: Vec::new() };
    let (mut at, mut out) = (places.start, Walk::default());
    while at < end {
        let io = |error| LogError::Io { doing: "reading", path: path.clone(), error };
        let len = match (end - at) >= FRAME as u64 {
            true => {
                let head: [u8; FRAME] = read.get(at, FRAME).map_err(io)?.try_into().unwrap_or_default();
                let word = |i: usize| u32::from_le_bytes([head[i], head[i + 1], head[i + 2], head[i + 3]]);
                let fits = (1..=LARGEST_RECORD).contains(&(word(0) as usize)) && framed(word(0) as usize) as u64 <= end - at;
                (fits && owner.seal(number, at, word(0), word(4)) == word(8)).then_some((word(0) as usize, word(4)))
            }
            false => None,
        };
        let Some((len, sum)) = len else {
            out.bad.get_or_insert(at);
            at = (at + 8).min(end); // records begin at multiples of 8: look for the next one
            continue;
        };
        let whole = framed(len);
        let frame = read.get(at, whole).map_err(io)?;
        let body = &frame[FRAME..FRAME + len];
        if crc32c(&[body]) != sum || frame[FRAME + len..].iter().any(|b| *b != 0) {
            out.bad.get_or_insert(at);
            at += whole as u64;
            continue;
        }
        let record = read_record(body).ok_or_else(|| LogError::Unreadable { path: path.clone(), at })?;
        match &record {
            Record::Mark(synced) => out.synced = out.synced.max(*synced),
            Record::Whole => out.whole = true,
            _ => {}
        }
        if out.bad.is_none() {
            each(record, at + FRAME as u64..at + (FRAME + len) as u64)?;
        } else {
            out.behind.push(at..at + whole as u64);
        }
        at += whole as u64;
    }
    Ok(out)
}

/// A file that was there when the log was opened. No head: it is damaged.
struct Found {
    file: Arc<dyn DiskFile>,
    head: Option<Head>,
    len: u64,
}

impl Found {
    fn is(&self, flag: u32) -> bool {
        self.head.is_some_and(|h| h.flags & flag != 0)
    }
}

/// The file that is written to.
struct Current {
    file: Arc<dyn DiskFile>,
    number: u64,
    /// Where the next record goes.
    end: u64,
    /// The end of the last record that is not a mark.
    said: u64,
    /// What the last mark says.
    synced: u64,
    /// Appends are refused, and why.
    refusing: Option<Refused>,
    /// The largest write that failed and was taken back, since one as large was made. The disk is full, as a rule.
    failed: usize,
    incomplete: bool,
    rewriting: bool,
    /// A sync of the file is under way. One at a time: the system tells one caller of a failed write-back, and the next
    /// that it is well.
    syncing: bool,
}

/// What a log says of itself: kept apart, so that nobody waits for the disk to read it.
#[derive(Default)]
struct Shown {
    end: AtomicU64,
    unsynced: AtomicU64,
    incomplete: AtomicBool,
    rewriting: AtomicBool,
    refusing: AtomicU8,
    failed: AtomicBool,
}

impl Shown {
    fn show(&self, c: &Current) {
        self.end.store(c.end, Relaxed);
        self.unsynced.store(c.said.saturating_sub(c.synced), Relaxed);
        self.incomplete.store(c.incomplete, Relaxed);
        self.rewriting.store(c.rewriting, Relaxed);
        self.refusing.store(c.refusing.map_or(0, |why| why as u8), Relaxed);
        self.failed.store(c.failed > 0, Relaxed);
    }
}

/// An open log. Appends, syncs and a rewrite may run at once.
pub struct Log {
    dir: PathBuf,
    disk: Arc<dyn Disk>,
    owner: Owner,
    current: Mutex<Current>,
    /// `syncing` ends.
    synced: Condvar,
    shown: Shown,
    /// Held as long as this is.
    _only: Option<crate::OwnershipLock>,
}

/// A sync of the file `number` is under way: ends that, and wakes who waits, however it ends. If it did not come back, what is
/// on the disk is not known.
struct UnderWay<'a> {
    log: &'a Log,
    number: u64,
    ended: bool,
}

impl Drop for UnderWay<'_> {
    fn drop(&mut self) {
        let mut c = self.log.current.lock();
        c.syncing = false;
        if !self.ended && c.number == self.number {
            c.refusing = Some(Refused::Sync);
            self.log.shown.show(&c);
        }
        self.log.synced.notify_all();
    }
}

/// A rewrite is under way: ends that, however it ends.
struct Rewriting<'a>(&'a Log);

impl Drop for Rewriting<'_> {
    fn drop(&mut self) {
        let mut c = self.0.current.lock();
        c.rewriting = false;
        self.0.shown.show(&c);
    }
}

/// What a [rewrite](Log::rewrite) did.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
#[non_exhaustive]
pub struct Rewritten {
    pub before: u64,
    pub after: u64,
    /// Bytes that were copied while appends waited.
    pub held_up: u64,
}

/// What a file with only what `ledger` holds would take, about.
pub(super) fn needs<B: Body>(ledger: &Ledger<B>) -> u64 {
    HEAD as u64 + ledger.live_bytes() + (framed(CONTENT) + 8) as u64 * ledger.live_len() as u64 + framed(25) as u64 * ledger.done_runs() as u64
}

fn name_of(number: u64) -> String {
    format!("log-{number:016x}")
}

fn number_of(name: &str) -> Option<u64> {
    numbered(name, "log-")
}

/// The number of a file whose name is `kind` and 16 digits. The last number is none: there has to be a next one.
fn numbered(name: &str, kind: &str) -> Option<u64> {
    let number = u64::from_str_radix(name.strip_prefix(kind)?, 16).ok()?;
    (number < u64::MAX && format!("{kind}{number:016x}") == name).then_some(number)
}

const UNFINISHED: &str = "new";
/// A damaged file is kept under this and its number.
const KEPT: &str = "damaged-";
/// Damage whose file somebody has taken away.
const UNNAMED: &str = "damaged-unnamed";

/// A name that a log gives to what it makes.
fn is_ours(name: &str) -> bool {
    number_of(name).is_some() || numbered(name, KEPT).is_some() || [UNFINISHED, UNNAMED, "log.lock"].contains(&name)
}

impl Log {
    /// Open the log of `config`, or begin one, and read what it holds.
    pub fn open<B: Stored>(config: &LogConfig) -> Result<Opened<B>, LogError> {
        let dir = &config.dir;
        let io = |doing| move |error| LogError::Io { doing, path: dir.clone(), error };
        if std::fs::symlink_metadata(dir).is_ok_and(|m| !m.is_dir()) && dir.is_file() {
            let mut first = [0u8; 6];
            let read = std::fs::File::open(dir).and_then(|mut f| io::Read::read_exact(&mut f, &mut first));
            return Err(match (read, &first) {
                (Ok(()), b"MTSWAL") => LogError::From2x { path: dir.clone(), of: "tuple-space" },
                (Ok(()), b"MBBWAL") => LogError::From2x { path: dir.clone(), of: "blackboard" },
                _ => LogError::NotALog { path: dir.clone() },
            });
        }
        // nothing is touched in a folder that is somebody else's; the root of a volume has a folder of the file system
        let held: Vec<String> = match std::fs::read_dir(dir) {
            Ok(entries) => entries.flatten().map(|e| e.file_name().to_string_lossy().into_owned()).collect(),
            Err(_) => Vec::new(), // not there yet, or making it says what is wrong
        };
        let other = held.iter().find(|n| !is_ours(n) && *n != "lost+found");
        if let Some(found) = other
            && !held.iter().any(|n| number_of(n).is_some() || n.starts_with(KEPT))
        {
            return Err(LogError::HoldsOthers { path: dir.clone(), found: found.clone() });
        }
        crate::owner_only::create_own_dir(dir).map_err(io("making"))?;
        crate::create_dir_all_synced(dir).map_err(io("making"))?;
        let only = crate::OwnershipLock::acquire(&dir.join("log")).map_err(|error| match error.kind() {
            io::ErrorKind::WouldBlock => LogError::InUse { path: dir.clone() },
            _ => LogError::Io { doing: "locking", path: dir.clone(), error },
        })?;
        // also what an operator made, or a copy brought here; and of a folder that holds more, the log's files alone
        if held.iter().all(|n| is_ours(n)) { crate::owner_only::close_all(dir) } else { crate::owner_only::close_files(dir, is_ours) }
        let disk = RealDisk { dir: dir.clone(), stream: format!("item-log/{}", config.store) };
        Log::open_on(Arc::new(disk), config, Some(only))
    }

    pub(super) fn open_on<B: Stored>(disk: Arc<dyn Disk>, config: &LogConfig, only: Option<crate::OwnershipLock>) -> Result<Opened<B>, LogError> {
        let owner = Owner { fleet: config.fleet, store: Fingerprint::of(&[config.store.as_bytes()]).0 };
        let path = |name: &str| config.dir.join(name);
        let io = |doing: &'static str, name: &str| {
            let path = path(name);
            move |error| LogError::Io { doing, path, error }
        };
        let names = disk.list().map_err(io("listing", ""))?;
        let mut files: BTreeMap<u64, Found> = BTreeMap::new();
        for number in names.iter().filter_map(|n| number_of(n)) {
            let name = name_of(number);
            let file = disk.open(&name).map_err(io("opening", &name))?;
            let len = file.len().map_err(io("reading", &name))?;
            let mut head = [0; HEAD];
            let head = if len >= HEAD as u64 {
                file.read(0, &mut head).map_err(io("reading", &name))?;
                owner.read_head(&head, number, path(&name))?
            } else {
                None
            };
            files.insert(number, Found { file, head, len });
        }
        // Read from the newest base on. Without one, or with a hole in the numbers, something is missing.
        let base = files.iter().rev().find(|(_, f)| f.is(BASE)).map(|(n, _)| *n);
        let last = files.keys().next_back().copied();
        let aside = base.and_then(|b| files[&b].head?.aside);
        let mut damaged = base.is_none() && !files.is_empty();
        if let (Some(b), Some(l)) = (base, last) {
            damaged |= files.range(b..).count() as u64 != l - b + 1 || files.range(b..).any(|(_, f)| f.head.is_none());
        }
        let mut ledger = Ledger::new();
        let (mut whole, mut cut, mut synced) = (false, None, HEAD as u64);
        let mut torn = false;
        let mut take = |ledger: &mut Ledger<B>, number: u64, may_be_a_crash: bool| -> Result<bool, LogError> {
            let Found { file, len, .. } = &files[&number];
            let source = Source { file: &**file, owner, number, path: path(&name_of(number)) };
            let mut apply = |record: Record<'_>, place: Range<u64>| {
                match record {
                    Record::Live { at, print, content } => {
                        let body = B::decode(content, print).ok_or_else(|| LogError::Unreadable { path: source.path.clone(), at: place.start - FRAME as u64 })?;
                        let _: Applied = ledger.apply(Change::Live { at, body });
                    }
                    Record::Done(run) => {
                        let _ = ledger.apply(Change::Done(run));
                    }
                    Record::Mark(_) | Record::Whole => {}
                }
                Ok(())
            };
            let found = walk(&source, HEAD as u64..(*len).max(HEAD as u64), &mut apply)?;
            whole |= found.whole;
            let Some(bad) = found.bad else {
                synced = found.synced;
                return Ok(false);
            };
            let crash = may_be_a_crash && bad >= found.synced;
            if crash {
                synced = found.synced;
                let whole: u64 = found.behind.iter().map(|r| r.end - r.start).sum();
                cut = Some((bad, Cut { bytes: len - bad - whole, records: found.behind.len() as u64 }));
                torn = !found.behind.is_empty();
            }
            for place in found.behind {
                walk(&source, place, &mut apply)?;
            }
            Ok(!crash)
        };
        for number in files.range(base.unwrap_or(0)..).map(|f| *f.0).collect::<Vec<_>>() {
            // only the end of a log that is whole up to there can be a crash's
            let may_be_a_crash = Some(number) == last && !damaged;
            damaged |= take(&mut ledger, number, may_be_a_crash)?;
        }
        if damaged {
            // What the files before the base still hold may be what is missing. (A crash in the middle of a rewrite leaves one.)
            for number in files.range(..base.unwrap_or(0)).map(|f| *f.0).collect::<Vec<_>>() {
                take(&mut ledger, number, false)?;
            }
        }
        // Nothing has been changed so far. From here on what is written is written so that a crash at any step leaves either
        // the files as they were or the new one.
        if names.iter().any(|n| n == UNFINISHED) {
            disk.remove(UNFINISHED).map_err(io("removing", UNFINISHED))?;
        }
        let incomplete = damaged || (!whole && files.range(base.unwrap_or(0)..).any(|(_, f)| f.is(INCOMPLETE)));
        let kept_name = |n: u64| format!("{KEPT}{n:016x}");
        let mut kept = Vec::new();
        // whole records behind a crash's damage: they are taken, and need a file without the hole
        let current = match (last, damaged || torn) {
            (Some(number), false) => {
                let Found { file, len, .. } = &files[&number];
                let mut end = *len;
                if let Some((bad, _)) = cut {
                    file.cut(bad).map_err(io("cutting", &name_of(number)))?;
                    end = bad;
                }
                // what an earlier life wrote and did not sync, too, before a mark says that it is
                if cut.is_some() || synced < end {
                    file.sync().map_err(io("syncing", &name_of(number)))?;
                }
                for n in files.range(..base.unwrap_or(0)).map(|f| *f.0) {
                    if aside.is_some_and(|(a, z)| (a..=z).contains(&n)) {
                        disk.rename(&name_of(n), &kept_name(n)).map_err(io("keeping", &name_of(n)))?;
                        kept.push(path(&kept_name(n)));
                    } else {
                        disk.remove(&name_of(n)).map_err(io("removing", &name_of(n)))?;
                    }
                }
                disk.sync_names().map_err(io("syncing", ""))?;
                Current { file: Arc::clone(file), number, end, said: end, synced: synced.min(end), refusing: None, failed: 0, incomplete, rewriting: false, syncing: false }
            }
            _ => {
                // past the files that were kept, too: none of them is ever written over
                let number = names.iter().filter_map(|n| numbered(n, KEPT)).chain(last).max().map_or(1, |l| l + 1);
                let set_aside = files.keys().next().zip(last).map(|(a, z)| (*a, z)).filter(|_| damaged);
                let head = Head { flags: BASE | if incomplete { INCOMPLETE } else { 0 }, number, aside: set_aside };
                let mut to = Writer::begin(&*disk, owner, head).map_err(io("writing", UNFINISHED))?;
                for (t, body) in ledger.live() {
                    to.change(&Change::Live { at: t.at, body: body.clone() })?.map_err(io("writing", UNFINISHED))?;
                }
                for run in ledger.done() {
                    to.change(&Change::<B>::Done(run))?.map_err(io("writing", UNFINISHED))?;
                }
                to.close().map_err(io("writing", UNFINISHED))?;
                disk.rename(UNFINISHED, &name_of(number)).map_err(io("naming", UNFINISHED))?;
                disk.sync_names().map_err(io("syncing", ""))?;
                // the new file is there to stay: only now is an old one given another name
                for n in files.keys() {
                    if damaged {
                        disk.rename(&name_of(*n), &kept_name(*n)).map_err(io("keeping", &name_of(*n)))?;
                        kept.push(path(&kept_name(*n)));
                    } else {
                        disk.remove(&name_of(*n)).map_err(io("removing", &name_of(*n)))?;
                    }
                }
                if !files.is_empty() {
                    disk.sync_names().map_err(io("syncing", ""))?;
                }
                Current { file: to.file, number, end: to.end, said: to.said, synced: to.said, refusing: None, failed: 0, incomplete, rewriting: false, syncing: false }
            }
        };
        let shown = Shown::default();
        shown.show(&current);
        let log = Log { dir: config.dir.clone(), disk, owner, current: Mutex::new(current), synced: Condvar::new(), shown, _only: only };
        log.mark_synced()?;
        let history = if incomplete { History::Incomplete } else if ledger.is_empty() { History::New } else { History::Whole };
        if let Some((_, cut)) = cut {
            tracing::warn!(log = %config.dir.display(), bytes = cut.bytes, records = cut.records, "item log: a crash left something behind the last synced record that is not whole; every whole record was taken");
        }
        let lost_with = (history == History::Incomplete).then(|| {
            let now = kept.iter().filter_map(|p| p.file_name()).map(|n| n.to_string_lossy().into_owned());
            let newest = names.iter().cloned().chain(now).filter(|n| numbered(n, KEPT).is_some()).max();
            newest.unwrap_or_else(|| UNNAMED.into())
        });
        if damaged {
            tracing::error!(log = %config.dir.display(), ?kept, live = ledger.live_len(), accept_incomplete = lost_with.as_deref().unwrap_or_default(), "item log: damaged before its last synced record; every whole record was taken, the file is kept, and the history is incomplete. The store serves once a whole one has filled it; where there is none, set `accept_incomplete` to the name given here, and what was lost is accepted");
        }
        Ok(Opened { log, ledger, history, cut: cut.map(|c| c.1), kept, lost_with })
    }

    /// Everything up to the end is on the disk: say so in the file, and put that on the disk too.
    fn mark_synced(&self) -> Result<(), LogError> {
        let mut c = self.current.lock();
        if c.synced < c.said {
            let to = c.said;
            self.mark(&mut c, to);
            self.shown.show(&c);
            let path = self.path(c.number);
            c.file.sync().map_err(|error| LogError::Io { doing: "syncing", path, error })?;
        }
        Ok(())
    }

    /// Write that all before `synced` is on the disk. If that cannot be written it is not said, which harms nothing.
    fn mark(&self, c: &mut Current, synced: u64) {
        let mut mark = Frames::default();
        mark.mark(synced);
        if self.write(c, mark).is_ok() {
            c.synced = synced;
        }
    }

    fn path(&self, number: u64) -> PathBuf {
        self.dir.join(name_of(number))
    }

    /// Write frames behind the last record, or nothing.
    fn write(&self, c: &mut Current, mut frames: Frames) -> Result<(), LogError> {
        if let Some(why) = &c.refusing {
            return Err(LogError::Refusing(*why));
        }
        frames.seal(&self.owner, c.number, c.end);
        if let Err(error) = c.file.append(&frames.bytes) {
            c.failed = c.failed.max(frames.bytes.len());
            // Part of it may be there. Take it back, or nothing may be written behind it.
            if let Err(e) = c.file.cut(c.end) {
                c.refusing = Some(Refused::Write);
                tracing::error!(log = %self.dir.display(), %error, cut = %e, "item log: a failed write could not be taken back; changes are refused until a rewrite");
            }
            self.shown.show(c);
            return Err(LogError::Io { doing: "writing", path: self.path(c.number), error });
        }
        c.end += frames.bytes.len() as u64;
        if frames.bytes.len() >= c.failed {
            c.failed = 0;
        }
        Ok(())
    }

    /// Whether there is room again for the largest write that failed: try, and take it back. Nobody may be writing any more, as on a
    /// node that gave its role away for this.
    fn try_for_room(&self) {
        let mut c = self.current.lock();
        if c.failed == 0 || c.refusing.is_some() {
            return;
        }
        let fits = c.file.append(&vec![0; c.failed]);
        match c.file.cut(c.end) {
            Ok(()) if fits.is_ok() => c.failed = 0,
            Ok(()) => {}
            Err(error) => {
                c.refusing = Some(Refused::Write);
                tracing::error!(log = %self.dir.display(), %error, "item log: what was written to try for room could not be taken back; changes are refused until a rewrite");
            }
        }
        self.shown.show(&c);
    }

    /// Write `changes` down, all or none. **Only then may they be applied.** `Ok` says that they are written, not that they
    /// are on the disk: that takes a [`sync`](Self::sync).
    pub fn append<B: Stored>(&self, changes: &[Change<B>]) -> Result<(), LogError> {
        let mut frames = Frames::default();
        for change in changes {
            frames.change(change)?;
        }
        if frames.starts.is_empty() {
            return Ok(());
        }
        let mut c = self.current.lock();
        self.write(&mut c, frames)?;
        c.said = c.end;
        self.shown.show(&c);
        Ok(())
    }

    /// Put on the disk all that was written before this was called, and mark it. Appends go on meanwhile.
    pub fn sync(&self) -> Result<(), LogError> {
        let mut c = self.current.lock();
        // What this caller asks for. Work goes on, and it does not wait for what is written after.
        let (asked_of, asked) = (c.number, c.said);
        loop {
            // Reached, or the file was rewritten meanwhile and synced with all of this in it. Neither helps if the file's name may
            // be lost with the power.
            if c.refusing != Some(Refused::Name) && (c.number != asked_of || c.synced >= asked) {
                return Ok(());
            }
            if let Some(why) = c.refusing {
                return Err(LogError::Refusing(why));
            }
            if !c.syncing {
                break;
            }
            self.synced.wait(&mut c);
        }
        c.syncing = true;
        let (file, number, upto) = (Arc::clone(&c.file), c.number, c.said);
        drop(c);
        let mut under_way = UnderWay { log: self, number, ended: false };
        let done = file.sync();
        under_way.ended = true;
        let mut c = self.current.lock();
        if c.number != number {
            return if c.refusing == Some(Refused::Name) { Err(LogError::Refusing(Refused::Name)) } else { Ok(()) };
        }
        if let Err(error) = done {
            // The kernel may have dropped what it could not write, and would call the next sync a success.
            c.refusing = Some(Refused::Sync);
            tracing::error!(log = %self.dir.display(), %error, "item log: a sync failed; changes are refused until a rewrite");
            self.shown.show(&c);
            return Err(LogError::Io { doing: "syncing", path: self.path(number), error });
        }
        if c.synced < upto {
            self.mark(&mut c, upto);
        }
        self.shown.show(&c);
        Ok(())
    }

    /// The store has its history again, from another store. Written and synced.
    pub fn made_whole(&self) -> Result<(), LogError> {
        {
            let mut c = self.current.lock();
            if !c.incomplete {
                return Ok(());
            }
            let mut frames = Frames::default();
            frames.add(|out| {
                out.push(WHOLE);
                Ok(())
            })?;
            self.write(&mut c, frames)?;
            c.said = c.end;
        }
        self.sync()?;
        let mut c = self.current.lock();
        c.incomplete = false;
        self.shown.show(&c);
        Ok(())
    }

    /// Whether damage took part of the history and nothing has made up for it.
    pub fn is_incomplete(&self) -> bool {
        self.shown.incomplete.load(Relaxed)
    }

    /// Why changes are refused, if they are.
    pub fn refusing(&self) -> Option<Refused> {
        let why = self.shown.refusing.load(Relaxed);
        [Refused::Write, Refused::Sync, Refused::Rename, Refused::Name].into_iter().find(|r| *r as u8 == why)
    }

    /// Whether it takes changes, as far as it knows: it refuses none, and no write failed that would not fit still. **A write that
    /// failed is one thing, a log that refuses is another:** here changes go on being tried, and smaller ones may fit.
    pub fn accepts(&self) -> bool {
        self.refusing().is_none() && !self.shown.failed.load(Relaxed)
    }

    /// Bytes in the file, and those of them that no sync has covered.
    pub fn bytes(&self) -> (u64, u64) {
        (self.shown.end.load(Relaxed), self.shown.unsynced.load(Relaxed))
    }

    /// The part of the upkeep that [`Store::maintain`](super::Store::maintain) does not do by itself.
    pub(super) fn look_for_room(&self) {
        if self.shown.failed.load(Relaxed) {
            self.try_for_room();
        }
    }

    /// Whether a [rewrite](Self::rewrite) is needed, or worth it: the file is large and more than twice what a new one would
    /// hold.
    pub(super) fn wants_rewrite(&self, needed: u64) -> bool {
        let end = self.shown.end.load(Relaxed);
        !self.shown.rewriting.load(Relaxed) && (self.refusing().is_some() || end > SMALL.max(needed.saturating_mul(2)))
    }

    /// Write a new file with only what the log still says, and go on in it.
    ///
    /// **Appends go on while it runs.** It copies what was written when it began, then what was written meanwhile, until
    /// little is left; only for that rest, at most 8 MiB, two syncs and a rename do appends wait. If they come faster than it
    /// copies, it gives up with [`LogError::Busy`] and nothing has changed. The old file is removed only after the new one, and its name,
    /// are on the disk. It needs that much room beside the old one.
    pub fn rewrite(&self) -> Result<Rewritten, LogError> {
        let (from, number, end) = {
            let mut c = self.current.lock();
            if c.rewriting {
                return Err(LogError::Busy);
            }
            c.rewriting = true;
            self.shown.show(&c);
            (Arc::clone(&c.file), c.number, c.end)
        };
        let under_way = Rewriting(self);
        let done = self.rewrite_from(from, number, end);
        drop(under_way);
        if done.is_err() {
            // `new` is taken away by the next rewrite or opening, if not here
            let _ = self.disk.remove(UNFINISHED);
        }
        done
    }

    fn rewrite_from(&self, from: Arc<dyn DiskFile>, number: u64, end: u64) -> Result<Rewritten, LogError> {
        let source = Source { file: &*from, owner: self.owner, number, path: self.path(number) };
        let new = |error| LogError::Io { doing: "writing", path: self.dir.join(UNFINISHED), error };
        // What the log says, from the log itself: it holds every change that was accepted, which memory may not yet.
        let mut says: Ledger<Place> = Ledger::new();
        let found = walk(&source, HEAD as u64..end, &mut |record, place| {
            match record {
                Record::Live { at, print, .. } => {
                    let _ = says.apply(Change::Live { at, body: Place { print, at: place.start, len: (place.end - place.start) as u32 } });
                }
                Record::Done(run) => {
                    let _ = says.apply(Change::Done(run));
                }
                Record::Mark(_) | Record::Whole => {}
            }
            Ok(())
        })?;
        if found.bad.is_some() {
            return Err(LogError::Damaged { path: source.path });
        }
        // a word that the history is whole again, if it is not synced yet, goes along in the head
        let incomplete = self.current.lock().incomplete && !found.whole;
        let head = Head { flags: BASE | if incomplete { INCOMPLETE } else { 0 }, number: number + 1, aside: None };
        let mut to = Writer::begin(&*self.disk, self.owner, head).map_err(new)?;
        let mut read = Reader { file: &*from, end, at: 0, held: Vec::new() };
        // in the order of the file, not of the ids: each part of it is read once
        let mut places: Vec<(u64, u32)> = says.live().map(|(_, place)| (place.at, place.len)).collect();
        places.sort_unstable();
        for (at, len) in places {
            let body = read.get(at, len as usize).map_err(|error| LogError::Io { doing: "reading", path: source.path.clone(), error })?;
            to.body(body)?.map_err(new)?;
        }
        for run in says.done() {
            to.change(&Change::<Place>::Done(run))?.map_err(new)?;
        }
        drop(says);
        to.flush().and_then(|()| to.file.sync()).map_err(new)?;
        let mut copied = end;
        // Each round copies what came during the one before it. Once that is no longer less than half, it is what comes in
        // the time of a sync, and another round gains nothing.
        let mut before = u64::MAX;
        loop {
            let now = self.current.lock().end;
            let rest = now - copied;
            if rest <= NEAR || rest > before / 2 {
                break;
            }
            self.copy(&source, copied..now, &mut to)?;
            to.flush().and_then(|()| to.file.sync()).map_err(new)?;
            (copied, before) = (now, rest);
        }
        let mut c = self.current.lock();
        let held_up = c.end - copied;
        if held_up > LAST_COPY {
            return Err(LogError::Busy);
        }
        self.copy(&source, copied..c.end, &mut to)?;
        to.close().map_err(new)?;
        let name = name_of(number + 1);
        if let Err(error) = self.disk.rename(UNFINISHED, &name) {
            // It may have been done all the same, and an opening would then read the new file: nothing more may go into this one.
            c.refusing = Some(Refused::Rename);
            self.shown.show(&c);
            return Err(new(error));
        }
        // From here the new file is the log, whatever comes: it has its name, and an opening would read it.
        let before = c.end;
        *c = Current { file: Arc::clone(&to.file), number: number + 1, end: to.end, said: to.said, synced: to.said, refusing: None, failed: 0, incomplete: c.incomplete, rewriting: true, syncing: c.syncing };
        if let Err(error) = self.disk.sync_names() {
            // The name may be lost with the power, and an opening would then read the old file: nothing more may go into this one.
            c.refusing = Some(Refused::Name);
            self.shown.show(&c);
            return Err(LogError::Io { doing: "syncing", path: self.dir.clone(), error });
        }
        self.shown.show(&c);
        let after = c.end;
        drop(c);
        if let Err(error) = self.disk.remove(&name_of(number)) {
            tracing::warn!(log = %self.dir.display(), %error, "item log: the old file was not removed; the next opening does");
        }
        Ok(Rewritten { before, after, held_up })
    }

    /// Copy the records at `places` as they are, but for marks.
    fn copy(&self, from: &Source<'_>, places: Range<u64>, to: &mut Writer) -> Result<(), LogError> {
        let new = |error| LogError::Io { doing: "writing", path: self.dir.join(UNFINISHED), error };
        let mut read = Reader { file: from.file, end: places.end, at: 0, held: Vec::new() };
        let mut keep = Vec::new();
        let found = walk(from, places, &mut |record, place| {
            if !matches!(record, Record::Mark(_)) {
                keep.push(place);
            }
            Ok(())
        })?;
        if found.bad.is_some() {
            return Err(LogError::Damaged { path: from.path.clone() });
        }
        for place in keep {
            let body = read.get(place.start, (place.end - place.start) as usize).map_err(|error| LogError::Io { doing: "reading", path: from.path.clone(), error })?;
            to.body(body)?.map_err(new)?;
        }
        Ok(())
    }
}

/// Where in a file a body is, in the place of the body.
#[derive(Clone)]
struct Place {
    print: Fingerprint,
    at: u64,
    len: u32,
}

impl Body for Place {
    fn fingerprint(&self) -> Fingerprint {
        self.print
    }
    fn size(&self) -> usize {
        self.len as usize
    }
}

impl Stored for Place {
    fn encode(&self, _: &mut Vec<u8>) -> Result<(), TooLong> {
        Ok(()) // never: the body is copied, not encoded
    }
    fn decode(_: &[u8], _: Fingerprint) -> Option<Self> {
        None
    }
}

/// Writes a new file from its head on.
struct Writer {
    file: Arc<dyn DiskFile>,
    owner: Owner,
    number: u64,
    /// The end of the file once `frames` is written.
    end: u64,
    /// The end of the last record that is not a mark.
    said: u64,
    frames: Frames,
}

impl Writer {
    fn begin(disk: &dyn Disk, owner: Owner, head: Head) -> io::Result<Writer> {
        let file = disk.create(UNFINISHED)?;
        file.append(&owner.head(&head))?;
        Ok(Writer { file, owner, number: head.number, end: HEAD as u64, said: HEAD as u64, frames: Frames::default() })
    }

    fn change<B: Stored>(&mut self, change: &Change<B>) -> Result<io::Result<()>, TooLong> {
        self.frames.change(change)?;
        Ok(self.if_full())
    }

    fn body(&mut self, body: &[u8]) -> Result<io::Result<()>, TooLong> {
        self.frames.add(|out| {
            out.extend_from_slice(body);
            Ok(())
        })?;
        Ok(self.if_full())
    }

    fn if_full(&mut self) -> io::Result<()> {
        if self.frames.bytes.len() >= WINDOW { self.flush() } else { Ok(()) }
    }

    /// The last of it: a mark that all before it is on the disk, and the sync that makes that true, of the mark too. The file
    /// has no name of a log's yet, so nobody reads the mark before.
    fn close(&mut self) -> io::Result<()> {
        self.flush()?;
        self.said = self.end;
        self.frames.mark(self.said);
        self.flush()?;
        self.file.sync()
    }

    fn flush(&mut self) -> io::Result<()> {
        let mut frames = std::mem::take(&mut self.frames);
        if frames.starts.is_empty() {
            return Ok(());
        }
        frames.seal(&self.owner, self.number, self.end);
        self.file.append(&frames.bytes)?;
        self.end += frames.bytes.len() as u64;
        Ok(())
    }
}
