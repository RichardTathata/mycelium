//! The names: a term, an id in it, and an id at a hop.

use crate::sim_seam;

const DATE_BITS: u32 = 48;
const RANDOM_BITS: u32 = 48;
/// A term dated later than this past the reader's clock is far ahead: its completions are refused ([`Judge`](super::Judge)).
pub const FAR_AHEAD_MS: u64 = 24 * 3_600_000;
/// How far past its own clock a store still dates a term after the newest one it knows. Half of [`FAR_AHEAD_MS`], so a
/// term dated as far ahead as others accept cannot push the next honest one past what they accept.
const FOLLOW_MS: u64 = FAR_AHEAD_MS / 2;
/// The last counter a term issues. The next one is no counter, so a run's end always fits.
pub const LAST_COUNTER: u32 = u32::MAX - 1;

/// One opening of one store: 48 bits of wall-clock milliseconds, then 48 random bits.
///
/// A store draws a term each time it is opened and never goes on with one from its log. So two stores opened from logs of
/// one earlier life issue different ids, and an id whose record was lost with a log's tail is not issued again.
#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub struct Term(u128);

impl Term {
    /// Draw a term for the node `node`, dated after `newest`, the newest term its store knows, unless that one is more
    /// than half of [`FAR_AHEAD_MS`] ahead of the clock.
    ///
    /// The clock and the random number come through the replay seam. `node` is mixed in, so two nodes whose clocks and
    /// generators agree still differ.
    pub(super) fn draw(node: &str, newest: Option<Term>) -> Term {
        let random = Term::mixed(node, sim_seam::rng_u64_below("item-ledger/term", u64::MAX));
        Term::dated(sim_seam::wall_now_ms(), newest, random)
    }

    pub(super) fn mixed(node: &str, random: u64) -> u64 {
        let mixed = super::Fingerprint::of(&[&random.to_be_bytes(), node.as_bytes()]);
        mixed.0[..6].iter().fold(0, |a, b| a << 8 | u64::from(*b))
    }

    /// A term of a test's choosing: the rule of [`IdSource::open`] without its clock and generator.
    #[cfg(any(test, feature = "test-util"))]
    pub fn for_test(now_ms: u64, newest: Option<Term>, random: u64) -> Term {
        Term::dated(now_ms, newest, random)
    }

    /// The rule of [`draw`](Self::draw) without its clock and generator: the low 48 bits of `random` are used.
    pub(super) fn dated(now_ms: u64, newest: Option<Term>, random: u64) -> Term {
        let date = match newest.map(Term::date_ms) {
            Some(n) if n < now_ms.saturating_add(FOLLOW_MS) => now_ms.max(n + 1),
            _ => now_ms,
        };
        let date = date.min((1 << DATE_BITS) - 1);
        Term(u128::from(date) << RANDOM_BITS | u128::from(random & ((1 << RANDOM_BITS) - 1)))
    }

    /// The wall clock the term is dated by, Unix milliseconds.
    pub fn date_ms(self) -> u64 {
        (self.0 >> RANDOM_BITS) as u64
    }
}

/// The name of one item, for ever: a term and a counter in it. Ids sort by the date of their term, then by counter.
///
/// Written as 32 lower-case hexadecimal digits, which sort as the ids do. This module reads and writes that text and no
/// JSON. A companion puts it in JSON **as a string**: it does not fit a number that JavaScript reads exactly.
#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub struct ItemId(u128); // the term, then the counter: as one number, 16 bytes in every map, where two fields take 32

impl ItemId {
    /// The id that follows, for the end of a range: of the next term where this is the last of one.
    pub(super) fn following(self) -> Option<ItemId> {
        self.0.checked_add(1).and_then(ItemId::from_u128).or_else(|| (self.0 >> 32).checked_add(1).filter(|t| *t < 1 << 96).and_then(|t| ItemId::from_u128(t << 32)))
    }

    /// The first id that there can be after all of `term`.
    pub(super) fn after_term(term: Term) -> Option<ItemId> {
        term.0.checked_add(1).filter(|t| *t < 1 << 96).and_then(|t| ItemId::from_u128(t << 32))
    }

    /// Before every id.
    pub const FIRST: ItemId = ItemId(0);

    /// `None` past [`LAST_COUNTER`].
    pub fn new(term: Term, counter: u32) -> Option<ItemId> {
        (counter <= LAST_COUNTER).then_some(ItemId(term.0 << 32 | u128::from(counter)))
    }

    pub fn term(self) -> Term {
        Term(self.0 >> 32)
    }

    pub fn counter(self) -> u32 {
        self.0 as u32
    }

    /// The 128 bits, as a log or a message carries them.
    pub fn to_u128(self) -> u128 {
        self.0
    }

    /// `None` for the one counter no term issues.
    pub fn from_u128(bits: u128) -> Option<ItemId> {
        ItemId::new(Term(bits >> 32), bits as u32)
    }
}

/// An item at one hop: what `take` hands out and `ack` or `complete` names. Written `<id>.<hop>`, the hop in decimal
/// without padding, so this text does **not** sort by hop: `….10` is before `….2`.
#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub struct ItemRef {
    pub id: ItemId,
    pub hop: u32,
}

impl ItemRef {
    /// The item one stage on. `None` at the last hop a `u32` counts.
    pub fn next(self) -> Option<ItemRef> {
        Some(ItemRef { id: self.id, hop: self.hop.checked_add(1)? })
    }
}

impl std::fmt::Display for ItemId {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        write!(f, "{:032x}", self.to_u128())
    }
}

impl std::fmt::Display for ItemRef {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        write!(f, "{}.{}", self.id, self.hop)
    }
}

/// The text is not an id, or not an item at a hop, exactly as this module writes them.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct IdParseError;

impl std::fmt::Display for IdParseError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str("not an item: 32 lower-case hexadecimal digits, a dot, and the hop in decimal")
    }
}

impl std::error::Error for IdParseError {}

/// Strict: one text for each id, so two spellings never name one item.
impl std::str::FromStr for ItemId {
    type Err = IdParseError;
    fn from_str(s: &str) -> Result<ItemId, IdParseError> {
        if s.len() != 32 || !s.bytes().all(|b| matches!(b, b'0'..=b'9' | b'a'..=b'f')) {
            return Err(IdParseError);
        }
        u128::from_str_radix(s, 16).ok().and_then(ItemId::from_u128).ok_or(IdParseError)
    }
}

/// Strict, as an id's: no sign, no leading zero, nothing after the hop.
impl std::str::FromStr for ItemRef {
    type Err = IdParseError;
    fn from_str(s: &str) -> Result<ItemRef, IdParseError> {
        let (id, hop) = s.split_once('.').ok_or(IdParseError)?;
        if hop.is_empty() || !hop.bytes().all(|b| b.is_ascii_digit()) || (hop.len() > 1 && hop.starts_with('0')) {
            return Err(IdParseError);
        }
        Ok(ItemRef { id: id.parse()?, hop: hop.parse().map_err(|_| IdParseError)? })
    }
}

/// Issues the ids of one term. The caller holds it under the lock its ledger is under. Not `Clone`: a copy would issue the
/// same ids.
#[derive(Debug)]
pub struct IdSource {
    term: Term,
    next: u32,
}

impl IdSource {
    /// A source for a store that `node` opens, or for a mirror that takes the role: a new term, dated after `newest`, the newest one
    /// the store knows ([`Ledger::newest_term`](super::Ledger::newest_term)), unless that one is more than half of
    /// [`FAR_AHEAD_MS`] ahead of the clock.
    pub fn open(node: &str, newest: Option<Term>) -> IdSource {
        IdSource { term: Term::draw(node, newest), next: 0 }
    }

    /// A source of a test's choosing. Two of one term issue the same ids.
    #[cfg(any(test, feature = "test-util"))]
    pub fn for_test(term: Term) -> IdSource {
        IdSource { term, next: 0 }
    }

    pub fn term(&self) -> Term {
        self.term
    }

    /// The id that [`issue`](Self::issue) gives next, unless the term is used up. No item of this term stands at it or after it.
    pub fn upcoming(&self) -> Option<ItemId> {
        ItemId::new(self.term, self.next)
    }

    /// The next id. `None` when the term is used up: [`open`](Self::open) another.
    pub fn issue(&mut self) -> Option<ItemId> {
        let id = ItemId::new(self.term, self.next)?;
        self.next += 1;
        Some(id)
    }

    /// Whether this source could have issued `id`; `false` for an id of another term.
    pub fn has_issued(&self, id: ItemId) -> bool {
        id.term() == self.term && id.counter() < self.next
    }

    /// An item under `id` came from elsewhere. Never issue it: a copy of this process may have.
    pub fn step_over(&mut self, id: ItemId) {
        if id.term() == self.term {
            self.next = self.next.max(id.counter() + 1);
        }
    }
}
