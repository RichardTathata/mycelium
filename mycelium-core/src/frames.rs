//! **How a file of records is laid out on disk**, for the node-local journals and for the KV's log and snapshot: a header with a marker, a length and two
//! checksums before each record, and how a write that a crash left unfinished is told from damage to what was acknowledged.
//!
//! Bytes alone: who owns a file, when it is synced and what is done about damage is its user's.

use sha2::{Digest, Sha256};
use std::io;

/// What stands before each record, little-endian:
///
/// | Bytes | What |
/// |---|---|
/// | 8 | the [`Kind`]'s marker |
/// | 4 | the record's length |
/// | 4 | how many bytes of its **group** stand before this frame (31 bits), and in the top bit whether the record is laid out in hex ([`IN_HEX`]) |
/// | 4 | the start of the SHA-256 of those eight |
/// | 8 | the start of the SHA-256 of the record |
///
/// The length has a sum of its own, or a changed one would read as a frame the file does not complete, and `open` would cut away all that follows. A group is the
/// frames one sync makes durable together; each append is one of its own, so the field is 0. It is there for a reader to tell the last group, which a power
/// loss can leave with a hole in it, from an earlier one, which was synced.
pub const HEADER: usize = 28;

/// What a file holds, by the marker its frames begin with: a file of one kind in the place of another is not read.
///
/// **Where the marker stands in such a file, a frame begins**, whoever chose what the records say: [`Kind::frame`] sees to it. Its first byte is in
/// it once, so the end of one frame and the start of the next form none.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Kind([u8; 8]);

/// A node-local journal.
pub const JOURNAL: Kind = Kind(*b"\xffMYCJNL\x01");
/// The KV's log.
pub const LOG: Kind = Kind(*b"\xffMYCLOG\x01");
/// The KV's snapshot.
pub const SNAPSHOT: Kind = Kind(*b"\xffMYCSNP\x01");

/// The record is laid out in hex, twice as long: laid out as it is, it would have put a marker into the frame. It is not refused for that. Certificates are in
/// these journals, whose owners choose a part of them, and one could keep the revocation of its key out of the journal.
const IN_HEX: u32 = 1 << 31;

impl Kind {
    /// The eight bytes that a frame of this kind begins with.
    pub fn marker(self) -> [u8; 8] {
        self.0
    }

    /// Whether the marker stands in `bytes`. Looked for by its first byte, a stretch at a time, for this is done for each write.
    fn marked(self, bytes: &[u8]) -> bool {
        const STRETCH: usize = 256;
        (0..bytes.len()).step_by(STRETCH).any(|at| {
            let stretch = &bytes[at..bytes.len().min(at + STRETCH)];
            stretch.contains(&self.0[0]) && bytes[at..bytes.len().min(at + STRETCH + self.0.len() - 1)].windows(self.0.len()).any(|w| w == self.0)
        })
    }

    /// Whether a good header of this kind stands anywhere in `file`: then it is a file of this kind, whatever its beginning became.
    pub fn stands_in(self, file: &[u8]) -> bool {
        file.windows(HEADER).enumerate().any(|(at, w)| w[0] == self.0[0] && w.first_chunk().is_some_and(|h| Head::read(self, h, at as u64).is_some()))
    }

    /// Whether `file` begins as one of this kind does.
    pub fn begins(self, file: &[u8]) -> bool {
        file.starts_with(&self.0)
    }

    /// A record as the file holds it: **the one place that lays a frame out**. A group of its own.
    pub fn frame(self, bytes: &[u8]) -> io::Result<Vec<u8>> {
        self.frame_in_group(bytes, 0)
    }

    /// [`frame`](Self::frame), with `before` bytes of its group before it.
    pub fn frame_in_group(self, bytes: &[u8], before: u32) -> io::Result<Vec<u8>> {
        let len = u32::try_from(bytes.len()).ok().filter(|_| before < IN_HEX).ok_or_else(|| io::Error::other("record too large"))?;
        let laid_out = |field: u32, body: &[u8]| {
            let head = [len.to_le_bytes(), field.to_le_bytes()].concat();
            [&self.0[..], &head, &Sha256::digest(&head)[..4], &Sha256::digest(bytes)[..8], body].concat()
        };
        let plain = laid_out(before, bytes);
        // In all of the frame: the end of the header and the first bytes of the record could form one together.
        if !self.marked(&plain[1..]) {
            return Ok(plain);
        }
        let hex: Vec<u8> = bytes.iter().flat_map(|b| [b >> 4, b & 15]).map(|n| b"0123456789abcdef"[n as usize]).collect();
        Ok(laid_out(before | IN_HEX, &hex))
    }
}

/// Why the frames of a file are not read to its end.
#[derive(Debug)]
pub enum NotRead {
    Io(io::Error),
    /// A frame is not what was written, and is no write that a crash left unfinished.
    Damage,
}

impl From<io::Error> for NotRead {
    fn from(e: io::Error) -> Self {
        Self::Io(e)
    }
}

/// What a header says.
#[derive(Clone, Copy)]
pub struct Head {
    /// The record's length.
    len: usize,
    /// How many bytes of its group stand before the header.
    pub before: u32,
    in_hex: bool,
    sum: [u8; 8],
}

impl Head {
    /// The header at `offset`, if it is what was written. No group begins before the file does.
    fn read(kind: Kind, header: &[u8; HEADER], offset: u64) -> Option<Self> {
        let of = |at: usize| u32::from_le_bytes(header[at..at + 4].try_into().expect("four bytes"));
        let good = header[..8] == kind.0 && Sha256::digest(&header[8..16])[..4] == header[16..20] && u64::from(of(12) & !IN_HEX) <= offset;
        good.then(|| Self { len: of(8) as usize, before: of(12) & !IN_HEX, in_hex: of(12) & IN_HEX != 0, sum: header[20..].try_into().expect("eight bytes") })
    }

    /// How many bytes of the file the record takes.
    pub fn takes(&self) -> usize {
        if self.in_hex { self.len.saturating_mul(2) } else { self.len }
    }

    /// The record itself, if it is what was written.
    pub fn record(&self, stored: Vec<u8>) -> Option<Vec<u8>> {
        let record = if self.in_hex {
            let digit = |b: u8| (b as char).to_digit(16).filter(|_| !b.is_ascii_uppercase()).map(|d| d as u8);
            stored.chunks(2).map(|two| Some(digit(two[0])? << 4 | digit(*two.get(1)?)?)).collect::<Option<Vec<u8>>>()?
        } else {
            stored
        };
        (Sha256::digest(&record)[..8] == self.sum).then_some(record)
    }
}

/// The header at `offset`, of a file of `file_len` bytes; `f` stands behind it then. `None` where the complete frames end there: at the end of the
/// file, or at a torn tail.
pub fn next_head(kind: Kind, f: &mut (impl io::Read + io::Seek), offset: u64, file_len: u64) -> Result<Option<Head>, NotRead> {
    let mut header = [0u8; HEADER];
    let there = file_len.saturating_sub(offset).min(HEADER as u64) as usize;
    f.seek(io::SeekFrom::Start(offset))?;
    match f.read_exact(&mut header[..there]) {
        Err(e) if e.kind() == io::ErrorKind::UnexpectedEof => return Ok(None),
        read => read?,
    }
    let begun = &header[..there.min(kind.0.len())];
    if there < HEADER && kind.0.starts_with(begun) {
        return Ok(None);
    }
    match Head::read(kind, &header, offset).filter(|_| there == HEADER) {
        // The writer appends a header and then exactly the bytes it promises, so one the file cannot satisfy is a torn tail. Asked before
        // anything is allocated for it.
        Some(head) => Ok(record_fits(head.takes(), offset, file_len).then_some(head)),
        None => torn_tail_or_damage(kind, f, offset, offset + HEADER as u64).map(|()| None),
    }
}

/// The least that a disk writes or leaves out: a part of a write that never arrived reads as zeros from its start, or from a multiple of
/// this, to the next one.
pub const SECTOR: u64 = 512;

/// **What a frame that is not good means**, for the open and for a reader alike: `Ok` where it was never acknowledged, `Err` for damage. The frame begins
/// at `offset`, and `end` is where it ends, or its header where that is not good.
///
/// **Never acknowledged: a part of the last group that never arrived.** A group is written at once and answered after its sync. A power loss before that can
/// leave the file at its new length with a hole in it, which reads as zeros, and good frames behind the hole. So both are asked for: zeros where the
/// frame should be, and that no frame of a later group stands behind it. A later group was begun only after this one was synced, and
/// then its zeros are damage to records that were acknowledged.
///
/// **What the records say decides nothing here.** The search takes for a frame only what begins with the marker, which stands in no record. So nobody
/// who chooses a record can put a later group behind a hole, which would keep the node from starting. Nor can he make later groups
/// disappear, which would have acknowledged records cut away.
///
/// **The price:** an acknowledged record of the last group, or the one last record, whose end the disk turned into zeros later looks the same, and is
/// cut. So is one with a changed byte that holds a whole sector of zeros of its own. So each cut is told, with its place and length, in the log and in the audit.
pub fn torn_tail_or_damage(kind: Kind, f: &mut (impl io::Read + io::Seek), offset: u64, end: u64) -> Result<(), NotRead> {
    if hole(kind, f, offset, end)? && !a_later_group_follows(kind, f, offset)? {
        return Ok(());
    }
    Err(NotRead::Damage)
}

/// Whether a part of the frame at `offset` never arrived: zeros up to the end of a sector or of the file, and that from
/// - the frame's start, or a sector's start within it;
/// - the end of a good header, `end` being then the end of the record;
/// - within a header that is not good, if it begins as one and its last eight bytes are zeros too, which no header's are.
fn hole(kind: Kind, f: &mut (impl io::Read + io::Seek), offset: u64, end: u64) -> io::Result<bool> {
    use io::Read as _;
    // `at` to the end of its sector.
    let mut rest = |at: u64| -> io::Result<Vec<u8>> {
        let mut rest = Vec::new();
        f.seek(io::SeekFrom::Start(at))?;
        io::Read::take(&mut *f, SECTOR - at % SECTOR).read_to_end(&mut rest)?;
        Ok(rest)
    };
    let zeros = |bytes: &[u8]| !bytes.is_empty() && bytes.iter().all(|b| *b == 0);
    let head = offset + HEADER as u64;
    if end > head && zeros(&rest(head)?) {
        return Ok(true);
    }
    if end == head {
        let mut header = rest(offset)?;
        if header.len() < HEADER {
            header.extend(rest(offset + header.len() as u64)?);
        }
        let begun = header.iter().rposition(|b| *b != 0).map_or(0, |last| last + 1);
        if begun <= HEADER - 8 && header.len() > begun && header[..begun.min(kind.0.len())] == kind.0[..begun.min(kind.0.len())] {
            return Ok(true);
        }
    }
    let mut at = offset;
    while at < end {
        if zeros(&rest(at)?) {
            return Ok(true);
        }
        at = (at / SECTOR + 1) * SECTOR;
    }
    Ok(false)
}

/// Whether a good frame behind `offset` belongs to a group that began behind it. It is looked for to the end of the file, a piece at a time: a hole
/// can be as long as the largest record.
fn a_later_group_follows(kind: Kind, f: &mut (impl io::Read + io::Seek), offset: u64) -> io::Result<bool> {
    use io::Read as _;
    const PIECE: u64 = 1024 * 1024;
    // What is read and not yet searched, from byte `at` of the file.
    let (mut at, mut piece) = (offset + 1, Vec::new());
    loop {
        f.seek(io::SeekFrom::Start(at + piece.len() as u64))?;
        let read = io::Read::take(&mut *f, PIECE).read_to_end(&mut piece)?;
        let mut from = 0;
        while let Some(found) = piece[from..].windows(kind.0.len()).position(|w| w == kind.0) {
            let here = from + found;
            let frame = at + here as u64;
            if let Some(header) = piece[here..].first_chunk::<HEADER>()
                && let Some(head) = Head::read(kind, header, frame)
                && frame - u64::from(head.before) > offset
            {
                return Ok(true);
            }
            from = here + 1;
        }
        if read == 0 {
            return Ok(false);
        }
        // A header can lie across two pieces.
        let searched = piece.len().saturating_sub(HEADER - 1);
        piece.drain(..searched);
        at += searched as u64;
    }
}

/// Can a record of `want` bytes actually be in this file, given that its length prefix started at
/// `prefix_offset`?
///
/// The writer appends a header with the length and then exactly that many bytes, so a length the file cannot
/// satisfy is a torn or corrupt tail rather than a record. Consulting this **before** allocating is
/// the whole point: `read_exact` would fail on such a record anyway, but only after
/// `vec![0u8; want]` had reserved and zeroed `want` bytes, and `want` is four bytes wide — a single
/// flipped bit in a length prefix asks for up to 4 GiB.
///
/// The journal is node-local, so this is corruption and disk error rather than an attacker. A
/// corrupt journal should be reported by the reader that finds it, not resolved by the allocator.
/// Found by the §12.6 trust-edge fuzz work.
fn record_fits(want: usize, prefix_offset: u64, file_len: u64) -> bool {
    let record_start = prefix_offset.saturating_add(HEADER as u64);
    want as u64 <= file_len.saturating_sub(record_start)
}

/// Where the good frames of a whole file end.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum End {
    /// At the end of the file.
    Clean,
    /// Before a write at this byte that a crash left unfinished.
    Torn(usize),
    /// Before a frame at this byte that is not what was written.
    Damage(usize),
}

impl Kind {
    /// **Hand the records of `file` to `each`, in order**, with the place of each, as far as they are good. `each` ends it with `false`, which reads as damage
    /// there: it could make nothing of a record that is what was written.
    pub fn records(self, file: &[u8], mut each: impl FnMut(usize, Vec<u8>) -> bool) -> End {
        let (mut f, mut at) = (io::Cursor::new(file), 0usize);
        while at < file.len() {
            let head = match next_head(self, &mut f, at as u64, file.len() as u64) {
                Ok(Some(head)) => head,
                Ok(None) => return End::Torn(at),
                Err(_) => return End::Damage(at),
            };
            let end = at + HEADER + head.takes();
            match head.record(file[at + HEADER..end].to_vec()) {
                Some(record) => {
                    if !each(at, record) {
                        return End::Damage(at);
                    }
                    at = end;
                }
                None => return if torn_tail_or_damage(self, &mut f, at as u64, end as u64).is_ok() { End::Torn(at) } else { End::Damage(at) },
            }
        }
        End::Clean
    }

    /// How many good frames stand in `file` from byte `at` on: what goes with a write that a crash left unfinished before them.
    pub fn good_behind(self, file: &[u8], at: usize) -> u64 {
        let (mut from, mut good) = (at, 0);
        while let Some(found) = file[from.min(file.len())..].windows(HEADER).position(|w| w[0] == self.0[0] && w[..8] == self.0) {
            let here = from + found;
            let head = file[here..].first_chunk().and_then(|h| Head::read(self, h, here as u64));
            let end = head.map_or(here + 1, |h| here + HEADER + h.takes());
            let is_good = head.zip(file.get(here + HEADER..end)).is_some_and(|(h, stored)| h.record(stored.to_vec()).is_some());
            good += u64::from(is_good);
            from = if is_good { end } else { here + 1 };
        }
        good
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// A frame's bytes, its two checksums among them, made here by Python's `hashlib` from the layout above: what a later release must still read.
    #[test]
    fn a_frame_is_pinned_byte_for_byte() {
        for (kind, before, record, laid_out) in [
            (JOURNAL, 0, &b"a record"[..], "ff4d59434a4e4c0108000000000000006cc16abd9b700ce8298dbf0761207265636f7264"),
            (LOG, 300, &b"a record"[..], "ff4d59434c4f4701080000002c010000ba379e809b700ce8298dbf0761207265636f7264"),
            (SNAPSHOT, 0, &b""[..], "ff4d5943534e50010000000000000000af5570f5e3b0c44298fc1c14"),
            (LOG, 0, &b"\xffMYCLOG\x01"[..], "ff4d59434c4f470108000000000000802a6ce22954e252a0b2da7d8266663464353934333463346634373031"),
        ] {
            let frame = kind.frame_in_group(record, before).unwrap();
            assert_eq!(frame.iter().map(|b| format!("{b:02x}")).collect::<String>(), laid_out, "{kind:?} {record:?}");
        }
    }

    /// The marker is found wherever it stands, across two stretches of the search too, and its first byte alone is not taken for it.
    #[test]
    fn the_marker_is_found_wherever_it_stands() {
        for at in 0..600 {
            let mut bytes = vec![0xff; 608];
            assert!(!LOG.marked(&bytes));
            bytes[at..at + 8].copy_from_slice(&LOG.marker());
            assert!(LOG.marked(&bytes) && !LOG.marked(&bytes[..at + 7]), "{at}");
        }
    }

    /// The bound itself, tested where it can actually be falsified.
    ///
    /// Boundary cases both ways: a record that exactly reaches EOF fits, one byte more does not,
    /// and the arithmetic saturates rather than wrapping on a cursor past the end of the file.
    #[test]
    fn a_record_fits_exactly_when_the_file_can_supply_it() {
        // A header at offset 0, then 10 bytes of record: a file of 38 holds it exactly.
        assert!(record_fits(10, 0, 38), "a record ending at EOF fits");
        assert!(!record_fits(11, 0, 38), "one byte past EOF does not");
        assert!(record_fits(0, 0, 28), "an empty record is still a record");

        // Mid-file, after an earlier record.
        assert!(record_fits(5, 20, 53), "a record ending at EOF fits, wherever it starts");
        assert!(!record_fits(6, 20, 53), "and one byte more does not");

        // A cursor at or past the end cannot admit anything, and must not wrap.
        assert!(!record_fits(1, 100, 50), "a prefix beyond EOF admits nothing");
        assert!(!record_fits(1, u64::MAX, 50), "and the arithmetic saturates");
        assert!(!record_fits(usize::MAX, 0, 14), "the widest possible claim is refused");
    }
}
