//! The messages of [`role`](super::role) as bytes.
//!
//! Little-endian, each list behind its count. The first byte is the format; another one is not read. A decoder takes a
//! message whole or not at all: a count that the bytes behind it cannot hold, a flag that is neither 0 nor 1, or bytes left
//! over make it no message.

use super::role::{Claim, Knows, Lease, Refusal, Reply, Request, Stand};
use super::{Ack, Answer, Ask, Change, Fingerprint, ItemId, ItemRef, Limits, PAGE_ENTRIES, PageError, Run, Stored, Term, Ticket, TooLong, put_part, take_part};
use crate::NodeId;

const FORMAT: u8 = 1;

/// The most a message may take beside the entries that [`Request::size`] and [`Answer::size`] count.
#[cfg(test)]
pub(super) const HEAD: usize = 512;

/// The most leases that one message carries. More of them go with the next.
const MOST_LEASES: usize = 1 << 20;
const MOST_KNOWN: usize = 16;

// ── writing ──

fn count(out: &mut Vec<u8>, n: usize) -> Result<(), TooLong> {
    let n = u32::try_from(n).map_err(|_| TooLong { bytes: n, most: u32::MAX as usize })?;
    out.extend_from_slice(&n.to_le_bytes());
    Ok(())
}

fn id(out: &mut Vec<u8>, id: ItemId) {
    out.extend_from_slice(&id.to_u128().to_le_bytes());
}

fn at(out: &mut Vec<u8>, at: ItemRef) {
    id(out, at.id);
    out.extend_from_slice(&at.hop.to_le_bytes());
}

/// A term crosses as the first id of it.
fn term(out: &mut Vec<u8>, term: Term) {
    id(out, ItemId::new(term, 0).unwrap_or(ItemId::FIRST));
}

fn maybe<T>(out: &mut Vec<u8>, value: Option<T>, put: impl FnOnce(&mut Vec<u8>, T)) {
    out.push(u8::from(value.is_some()));
    if let Some(value) = value {
        put(out, value);
    }
}

fn run(out: &mut Vec<u8>, run: &Run) {
    id(out, run.first());
    out.extend_from_slice(&run.count().to_le_bytes());
    out.extend_from_slice(&run.hop().to_le_bytes());
}

fn item<B: Stored>(out: &mut Vec<u8>, place: ItemRef, body: &B) -> Result<(), TooLong> {
    at(out, place);
    out.extend_from_slice(&body.fingerprint().0);
    let start = out.len();
    out.extend_from_slice(&[0; 4]);
    body.encode(out)?;
    let len = out.len() - start - 4;
    let len = u32::try_from(len).map_err(|_| TooLong { bytes: len, most: u32::MAX as usize })?;
    out[start..start + 4].copy_from_slice(&len.to_le_bytes());
    Ok(())
}

fn node(out: &mut Vec<u8>, node: &NodeId) -> Result<(), TooLong> {
    put_part(out, node.to_string().as_bytes())
}

fn stand_byte(stand: Stand) -> u8 {
    match stand {
        Stand::Opening => 0,
        Stand::Candidate => 1,
        Stand::Filling => 2,
        Stand::Serving => 3,
        Stand::Mirror => 4,
    }
}

fn claim(out: &mut Vec<u8>, c: &Claim) -> Result<(), TooLong> {
    out.push(stand_byte(c.stand));
    maybe(out, c.term, term);
    out.extend([c.configured, c.logged, c.accepts, c.empty, c.whole].map(u8::from));
    out.extend_from_slice(&c.held.to_le_bytes());
    maybe(out, c.newest, id);
    out.extend_from_slice(&c.digest.to_le_bytes());
    out.push(u8::from(c.follows.is_some()));
    if let Some(n) = &c.follows {
        node(out, n)?;
    }
    maybe(out, c.ended, term);
    maybe(out, c.upcoming, id);
    count(out, c.knows.len())?;
    for k in &c.knows {
        node(out, &k.node)?;
        maybe(out, k.term, term);
        out.push(u8::from(k.before));
    }
    Ok(())
}

fn leases(out: &mut Vec<u8>, leases: &[Lease]) -> Result<(), TooLong> {
    count(out, leases.len())?;
    for (place, ms) in leases {
        at(out, *place);
        out.extend_from_slice(&ms.to_le_bytes());
    }
    Ok(())
}

pub(super) fn request<B: Stored>(request: &Request<B>) -> Result<Vec<u8>, TooLong> {
    let mut out = Vec::with_capacity(256);
    out.push(FORMAT);
    match request {
        Request::State { claim: c, list } => {
            out.push(1);
            claim(&mut out, c)?;
            out.push(u8::from(*list));
        }
        Request::Compare { ask, leases: l } => {
            out.push(2);
            term(&mut out, ask.of);
            id(&mut out, ask.from);
            maybe(&mut out, ask.to, id);
            count(&mut out, ask.limits.entries)?;
            count(&mut out, ask.limits.bytes)?;
            count(&mut out, ask.live.len())?;
            for t in &ask.live {
                at(&mut out, t.at);
                out.extend_from_slice(&t.print.0);
            }
            count(&mut out, ask.done.len())?;
            ask.done.iter().for_each(|r| run(&mut out, r));
            leases(&mut out, l)?;
        }
        Request::Leaves { of, you } => {
            out.push(4);
            term(&mut out, *of);
            out.push(u8::from(*you));
        }
        Request::Values { to, of, changes, leases: l } => {
            out.push(3);
            term(&mut out, *to);
            term(&mut out, *of);
            count(&mut out, changes.len())?;
            for change in changes {
                match change {
                    Change::Live { at, body } => {
                        out.push(1);
                        item(&mut out, *at, body)?;
                    }
                    Change::Done(r) => {
                        out.push(2);
                        run(&mut out, r);
                    }
                }
            }
            leases(&mut out, l)?;
        }
    }
    Ok(out)
}

pub(super) fn reply<B: Stored>(reply: &Reply<B>) -> Result<Vec<u8>, TooLong> {
    let mut out = Vec::with_capacity(256);
    out.push(FORMAT);
    match reply {
        Reply::State { claim: c, list } => {
            out.push(1);
            claim(&mut out, c)?;
            maybe(&mut out, *list, |out, n| out.extend_from_slice(&n.to_le_bytes()));
        }
        Reply::Compare(answer) => {
            out.push(2);
            term(&mut out, answer.of);
            id(&mut out, answer.from);
            maybe(&mut out, answer.to, id);
            count(&mut out, answer.live.len())?;
            for (place, body) in &answer.live {
                item(&mut out, *place, body)?;
            }
            count(&mut out, answer.done.len())?;
            answer.done.iter().for_each(|r| run(&mut out, r));
            count(&mut out, answer.want.len())?;
            answer.want.iter().for_each(|w| at(&mut out, *w));
            out.extend_from_slice(&answer.took.to_le_bytes());
            out.extend_from_slice(&answer.refused.to_le_bytes());
        }
        Reply::Values(ack) => {
            out.push(3);
            term(&mut out, ack.of);
            out.extend_from_slice(&ack.refused.to_le_bytes());
        }
        Reply::No(why) => {
            out.push(4);
            out.extend_from_slice(&match why {
                Refusal::NotMine(stand) => [1, stand_byte(*stand)],
                Refusal::OtherLife => [2, 0],
                Refusal::NotYet => [3, 0],
                Refusal::Log => [4, 0],
                Refusal::Page(PageError::Range) => [5, 1],
                Refusal::Page(PageError::Order) => [5, 2],
                Refusal::Page(PageError::Size) => [5, 3],
                Refusal::Page(PageError::OtherLife) => [5, 4],
                Refusal::NotAllowed => [6, 0],
            });
        }
    }
    Ok(out)
}

// ── reading ──

struct Reader<'a>(&'a [u8]);

impl<'a> Reader<'a> {
    fn bytes<const N: usize>(&mut self) -> Option<[u8; N]> {
        let (head, rest) = self.0.split_first_chunk()?;
        self.0 = rest;
        Some(*head)
    }

    fn byte(&mut self) -> Option<u8> {
        self.bytes::<1>().map(|b| b[0])
    }

    fn yes(&mut self) -> Option<bool> {
        match self.byte()? {
            0 => Some(false),
            1 => Some(true),
            _ => None,
        }
    }

    fn u32(&mut self) -> Option<u32> {
        self.bytes().map(u32::from_le_bytes)
    }

    fn u64(&mut self) -> Option<u64> {
        self.bytes().map(u64::from_le_bytes)
    }

    fn u128(&mut self) -> Option<u128> {
        self.bytes().map(u128::from_le_bytes)
    }

    fn id(&mut self) -> Option<ItemId> {
        self.u128().and_then(ItemId::from_u128)
    }

    fn at(&mut self) -> Option<ItemRef> {
        Some(ItemRef { id: self.id()?, hop: self.u32()? })
    }

    fn term(&mut self) -> Option<Term> {
        self.id().filter(|id| id.counter() == 0).map(ItemId::term)
    }

    fn maybe<T>(&mut self, take: impl FnOnce(&mut Self) -> Option<T>) -> Option<Option<T>> {
        if self.yes()? { take(self).map(Some) } else { Some(None) }
    }

    fn node(&mut self) -> Option<NodeId> {
        std::str::from_utf8(take_part(&mut self.0)?).ok()?.parse().ok()
    }

    /// `each` takes at least `least` bytes, so a count that lies makes no room for what cannot come.
    fn list<T>(&mut self, most: usize, least: usize, mut each: impl FnMut(&mut Self) -> Option<T>) -> Option<Vec<T>> {
        let n = self.u32()? as usize;
        if n > most || n > self.0.len() / least {
            return None;
        }
        let mut out = Vec::with_capacity(n);
        for _ in 0..n {
            out.push(each(self)?);
        }
        Some(out)
    }

    fn run(&mut self) -> Option<Run> {
        Run::new(self.id()?, self.u32()?, self.u32()?)
    }

    fn item<B: Stored>(&mut self) -> Option<(ItemRef, B)> {
        let place = self.at()?;
        let print = Fingerprint(self.bytes()?);
        Some((place, B::decode(take_part(&mut self.0)?, print)?))
    }

    fn leases(&mut self) -> Option<Vec<Lease>> {
        self.list(MOST_LEASES, 28, |r| Some((r.at()?, r.u64()?)))
    }

    fn stand(&mut self) -> Option<Stand> {
        [Stand::Opening, Stand::Candidate, Stand::Filling, Stand::Serving, Stand::Mirror].get(self.byte()? as usize).copied()
    }

    fn claim(&mut self) -> Option<Claim> {
        let stand = self.stand()?;
        let term = self.maybe(Self::term)?;
        let (configured, logged, accepts, empty, whole) = (self.yes()?, self.yes()?, self.yes()?, self.yes()?, self.yes()?);
        Some(Claim {
            stand,
            term,
            configured,
            logged,
            accepts,
            empty,
            whole,
            held: self.u64()?,
            newest: self.maybe(Self::id)?,
            digest: self.u128()?,
            follows: self.maybe(Self::node)?,
            ended: self.maybe(Self::term)?,
            upcoming: self.maybe(Self::id)?,
            knows: self.list(MOST_KNOWN, 6, |r| Some(Knows { node: r.node()?, term: r.maybe(Self::term)?, before: r.yes()? }))?,
        })
    }
}

/// The whole of `bytes`, read by `take`.
fn whole<'a, T>(bytes: &'a [u8], take: impl FnOnce(&mut Reader<'a>) -> Option<T>) -> Option<T> {
    let mut r = Reader(bytes);
    if r.byte()? != FORMAT {
        return None;
    }
    take(&mut r).filter(|_| r.0.is_empty())
}

pub(super) fn read_request<B: Stored>(bytes: &[u8]) -> Option<Request<B>> {
    whole(bytes, |r| {
        Some(match r.byte()? {
            1 => Request::State { claim: r.claim()?, list: r.yes()? },
            2 => {
                let (of, from, to) = (r.term()?, r.id()?, r.maybe(Reader::id)?);
                let mut ask = Ask::new(of, from, to, Limits::new(r.u32()? as usize, r.u32()? as usize));
                ask.live = r.list(PAGE_ENTRIES, 36, |r| Some(Ticket { at: r.at()?, print: Fingerprint(r.bytes()?) }))?;
                ask.done = r.list(PAGE_ENTRIES, 24, Reader::run)?;
                Request::Compare { ask, leases: r.leases()? }
            }
            3 => {
                let (to, of) = (r.term()?, r.term()?);
                let changes = r.list(PAGE_ENTRIES, 25, |r| match r.byte()? {
                    1 => r.item().map(|(at, body)| Change::Live { at, body }),
                    2 => r.run().map(Change::Done),
                    _ => None,
                })?;
                Request::Values { to, of, changes, leases: r.leases()? }
            }
            4 => Request::Leaves { of: r.term()?, you: r.yes()? },
            _ => return None,
        })
    })
}

pub(super) fn read_reply<B: Stored>(bytes: &[u8]) -> Option<Reply<B>> {
    whole(bytes, |r| {
        Some(match r.byte()? {
            1 => Reply::State { claim: r.claim()?, list: r.maybe(Reader::u64)? },
            2 => {
                let mut answer = Answer::new(r.term()?, r.id()?, r.maybe(Reader::id)?);
                answer.live = r.list(PAGE_ENTRIES, 40, Reader::item)?;
                answer.done = r.list(PAGE_ENTRIES, 24, Reader::run)?;
                answer.want = r.list(PAGE_ENTRIES, 20, Reader::at)?;
                (answer.took, answer.refused) = (r.u32()?, r.u32()?);
                Reply::Compare(answer)
            }
            3 => Reply::Values(Ack { of: r.term()?, refused: r.u32()? }),
            4 => Reply::No(match r.bytes()? {
                [1, s] => Refusal::NotMine(Reader(&[s]).stand()?),
                [2, 0] => Refusal::OtherLife,
                [3, 0] => Refusal::NotYet,
                [4, 0] => Refusal::Log,
                [5, 1] => Refusal::Page(PageError::Range),
                [5, 2] => Refusal::Page(PageError::Order),
                [5, 3] => Refusal::Page(PageError::Size),
                [5, 4] => Refusal::Page(PageError::OtherLife),
                [6, 0] => Refusal::NotAllowed,
                _ => return None,
            }),
            _ => return None,
        })
    })
}
