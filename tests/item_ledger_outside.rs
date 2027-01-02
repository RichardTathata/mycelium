//! What a companion does with `mycelium::item_ledger`, from outside the crate: build and read every type of a page and of a
//! message, as a decoder does, and carry a pass from store to store.

use mycelium::item_ledger::{
    Ack, Answer, Ask, Body, Change, ENTRY_BYTES, FAR_AHEAD_MS, Fingerprint, IdSource, ItemId, ItemRef, Judge, LARGEST_BODY, Lane, Ledger, Limits, Offer, PageError, Pass, Run, Standing, Term, Ticket, Value,
};

#[derive(Clone, Debug, PartialEq)]
struct Item {
    text: String,
    print: Fingerprint,
}
impl Item {
    fn new(text: &str) -> Item {
        Item { text: text.into(), print: Fingerprint::of(&[text.as_bytes()]) }
    }
}
impl Body for Item {
    fn fingerprint(&self) -> Fingerprint {
        self.print
    }
    fn size(&self) -> usize {
        self.text.len()
    }
}

// A message as plain numbers and strings: what crosses, and is all that the other side has.
type WireRun = (u128, u32, u32);
type WireItem = (u128, u32, String);
fn wire_run(r: &Run) -> WireRun {
    (r.first().to_u128(), r.count(), r.hop())
}
fn run(w: &WireRun) -> Run {
    Run::new(ItemId::from_u128(w.0).unwrap(), w.1, w.2).unwrap()
}
fn at(id: u128, hop: u32) -> ItemRef {
    ItemRef { id: ItemId::from_u128(id).unwrap(), hop }
}
/// A term crosses as the first id of it.
fn wire_term(t: Term) -> u128 {
    ItemId::new(t, 0).unwrap().to_u128()
}
fn term(w: u128) -> Term {
    ItemId::from_u128(w).unwrap().term()
}

fn ask_over_the_wire(q: &Ask) -> Ask {
    let live: Vec<(u128, u32, [u8; 16])> = q.live.iter().map(|t| (t.at.id.to_u128(), t.at.hop, t.print.0)).collect();
    let (done, of, from, to) = (q.done.iter().map(wire_run).collect::<Vec<_>>(), wire_term(q.of), q.from.to_u128(), q.to.map(ItemId::to_u128));
    let (entries, bytes) = (q.limits.entries, q.limits.bytes);
    let mut q = Ask::new(term(of), ItemId::from_u128(from).unwrap(), to.and_then(ItemId::from_u128), Limits::new(entries, bytes));
    q.live = live.into_iter().map(|(id, hop, print)| Ticket { at: at(id, hop), print: Fingerprint(print) }).collect();
    q.done = done.iter().map(run).collect();
    q
}

fn answer_over_the_wire(a: &Answer<Item>) -> Answer<Item> {
    let live: Vec<WireItem> = a.live.iter().map(|(at, b)| (at.id.to_u128(), at.hop, b.text.clone())).collect();
    let want: Vec<(u128, u32)> = a.want.iter().map(|at| (at.id.to_u128(), at.hop)).collect();
    let mut b = Answer::new(term(wire_term(a.of)), ItemId::from_u128(a.from.to_u128()).unwrap(), a.to.map(|t| ItemId::from_u128(t.to_u128()).unwrap()));
    b.live = live.into_iter().map(|(id, hop, text)| (at(id, hop), Item::new(&text))).collect();
    b.done = a.done.iter().map(wire_run).map(|w| run(&w)).collect();
    b.want = want.into_iter().map(|(id, hop)| at(id, hop)).collect();
    (b.took, b.refused) = (a.took, a.refused);
    b
}

fn message_over_the_wire(m: &[Change<Item>]) -> Vec<Change<Item>> {
    enum Wire {
        Live(WireItem),
        Done(WireRun),
    }
    let wire: Vec<Wire> = m.iter().map(|c| match c {
        Change::Live { at, body } => Wire::Live((at.id.to_u128(), at.hop, body.text.clone())),
        Change::Done(r) => Wire::Done(wire_run(r)),
    }).collect();
    wire.into_iter().map(|w| match w {
        Wire::Live((id, hop, text)) => Change::Live { at: at(id, hop), body: Item::new(&text) },
        Wire::Done(w) => Change::Done(run(&w)),
    }).collect()
}

/// Two stores of a companion, each with its own term, become equal by messages that are taken apart and built again.
#[test]
fn a_pass_is_carried_by_what_a_companion_can_build_and_read() {
    let now = 1_800_000_000_000;
    let (mut ours, mut theirs) = (IdSource::open("10.0.0.1:7000", None), IdSource::open("10.0.0.2:7000", None));
    let (mut a, mut b) = (Ledger::<Item>::new(), Ledger::<Item>::new());
    let mut lane = Lane::default();
    for i in 0..4 {
        let (ids, l) = if i % 2 == 0 { (&mut ours, &mut a) } else { (&mut theirs, &mut b) };
        let item = ItemRef { id: ids.issue().unwrap(), hop: 0 };
        let did = l.apply(Change::Live { at: item, body: Item::new(&format!("item {i}")) });
        lane.arrive(did.ticket.unwrap());
        if i >= 2 {
            assert_eq!(l.apply(Change::Done(Run::one(item))).ended.len(), 1);
        }
    }
    let (here, there) = (Judge::new(now, &ours), Judge::new(now, &theirs));
    let limits = Limits::new(1, 10 * ENTRY_BYTES);
    let mut pass = Pass::new(theirs.term(), a.newest().max(b.newest()), &[ours.upcoming().unwrap(), theirs.upcoming().unwrap()]);
    while let Some(ask) = pass.ask(&a, &limits) {
        let (answer, changes) = b.answer(&ask_over_the_wire(&ask), &there, &Limits::default()).unwrap();
        for c in changes {
            assert!(b.apply(c).changed);
        }
        let step = pass.take(&a, &ask, answer_over_the_wire(&answer), &here, &limits).unwrap();
        for c in step.changes {
            let did = a.apply(c);
            assert!(did.changed && did.conflict.is_none());
        }
        let mut acks = Vec::new();
        for m in &step.send {
            let got = b.receive(message_over_the_wire(m), &there).unwrap();
            assert_eq!(got.ack.refused, 0);
            for c in got.take {
                assert!(b.apply(c).changed);
            }
            acks.push(Ack { of: term(wire_term(got.ack.of)), refused: got.ack.refused });
        }
        pass.confirm(step.then, &acks).unwrap();
    }
    assert!(pass.is_over() && !pass.ended());
    assert_eq!((a.digest(), a.live_len(), a.done_runs(), pass.refused()), (b.digest(), 2, 2, (0, 0)));
    // the lane hands out what is live, by what the ledger says
    let judge = |t: &Ticket| match a.value(t.at.id) {
        Some(Value { hop, standing: Standing::Live(print) }) if (hop, print) == (t.at.hop, t.print) => Offer::Take,
        _ => Offer::Drop,
    };
    let first = lane.next(judge).unwrap();
    assert_eq!(a.body(first.at).unwrap().text, "item 0");
    assert_eq!(first.at.to_string().parse(), Ok(first.at));
}

/// The errors a companion tells apart, and the constants its write doors use.
#[test]
fn what_a_companion_refuses_it_can_name() {
    let (ids, other) = (IdSource::open("n", None), IdSource::open("n", None));
    let l = Ledger::<Item>::new();
    let ask = Ask::new(other.term(), ItemId::FIRST, None, Limits::default());
    let e = l.answer(&ask, &Judge::new(0, &ids), &Limits::default()).unwrap_err();
    assert!(e == PageError::OtherLife && e.to_string().contains("another life"));
    const { assert!(LARGEST_BODY > 9 * 1024 * 1024 && FAR_AHEAD_MS > 0) };
}
