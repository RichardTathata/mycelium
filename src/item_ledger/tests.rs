use super::*;
use std::collections::BTreeMap;

#[derive(Clone, Debug, PartialEq, Eq)]
struct Text(&'static str, usize);
impl Body for Text {
    fn fingerprint(&self) -> Fingerprint {
        let mut print = [0; 16]; // not a hash: the tests make many, and each content of theirs is a letter or word and a size
        self.0.bytes().zip(&mut print).for_each(|(b, p)| *p = b);
        print[8..].copy_from_slice(&(self.1 as u64).to_be_bytes());
        Fingerprint(print)
    }
    fn size(&self) -> usize {
        self.1
    }
}
type L = Ledger<Text>;

/// `Fingerprint::of(&["ab", "c"])`, computed with Python's hashlib.
const FINGERPRINT_AB_C: [u8; 16] = [0x60, 0x1d, 0x54, 0x76, 0xe2, 0xcc, 0xfe, 0x2c, 0x87, 0xa2, 0xbb, 0xa7, 0xa3, 0x22, 0x65, 0x97];
const NOW: u64 = 1_800_000_000_000;
const HOUR: u64 = 3_600_000;
const HONEST: Judge<'static> = Judge { now_ms: NOW, own: None };

/// A generator of the test's own, so a failure names a round that fails again.
struct Rng(u64);
impl Rng {
    fn below(&mut self, n: u64) -> u64 {
        self.0 = self.0.wrapping_add(0x9E37_79B9_7F4A_7C15);
        let mut z = self.0;
        z = (z ^ (z >> 30)).wrapping_mul(0xBF58_476D_1CE4_E5B9);
        z = (z ^ (z >> 27)).wrapping_mul(0x94D0_49BB_1331_11EB);
        (z ^ (z >> 31)) % n
    }
}
fn term(n: u64) -> Term {
    Term::dated(NOW + n, None, n)
}
fn id(t: u64, counter: u32) -> ItemId {
    ItemId::new(term(t), counter).unwrap()
}
fn at(t: u64, counter: u32, hop: u32) -> ItemRef {
    ItemRef { id: id(t, counter), hop }
}
fn live(at: ItemRef, body: Text) -> Change<Text> {
    Change::Live { at, body }
}
fn done(t: u64, counter: u32, len: u32, hop: u32) -> Change<Text> {
    Change::Done(Run::new(id(t, counter), len, hop).unwrap())
}
/// Apply, where the test looks at the ledger and not at the answer.
fn set(l: &mut L, c: Change<Text>) {
    let _ = l.apply(c);
}
fn change(r: &mut Rng, terms: u64, ids: u32) -> Change<Text> {
    let (t, c, hop) = (r.below(terms), r.below(u64::from(ids)) as u32, r.below(3) as u32);
    if r.below(2) == 0 { live(at(t, c, hop), Text(["a", "b"][r.below(2) as usize], 1 + r.below(9) as usize)) } else { done(t, c, 1 + r.below(5) as u32, hop) }
}

/// The plain rule: a map from id to value, and for each change the larger one. Nothing of the ledger's is used but the
/// order of `Value`, which `the_order_is_the_models` pins.
#[derive(Default, Clone, PartialEq, Debug)]
struct Plain(BTreeMap<ItemId, Value>);
impl Plain {
    fn apply(&mut self, c: &Change<Text>) {
        let mut raise = |id, v: Value| {
            let e = self.0.entry(id).or_insert(v);
            *e = v.max(*e);
        };
        match c {
            Change::Live { at, body } => raise(at.id, Value { hop: at.hop, standing: Standing::Live(body.fingerprint()) }),
            Change::Done(r) => (0..r.count()).for_each(|k| raise(ItemId::new(r.first().term(), r.first().counter() + k).unwrap(), Value { hop: r.hop(), standing: Standing::Done })),
        }
    }
    fn of(l: &L) -> Plain {
        let mut p = Plain::default();
        for (t, b) in l.live() {
            p.apply(&live(t.at, b.clone()));
        }
        for r in l.done() {
            for k in 0..r.count() {
                assert!(p.0.insert(ItemId::new(r.first().term(), r.first().counter() + k).unwrap(), Value { hop: r.hop(), standing: Standing::Done }).is_none(), "an id is live and done, or in two runs");
            }
        }
        p
    }
}
/// What must hold of any ledger: runs of one hop that touch are one, and the digest is that of its content.
fn canonical(l: &L) {
    let runs: Vec<Run> = l.done().collect();
    for w in runs.windows(2) {
        let touch = w[0].last().term() == w[1].first().term() && w[0].last().counter() + 1 == w[1].first().counter();
        assert!(!(touch && w[0].hop() == w[1].hop()), "two runs that should be one: {w:?}");
    }
    let mut again = L::new();
    runs.iter().rev().for_each(|r| set(&mut again, Change::Done(*r)));
    l.live().for_each(|(t, b)| set(&mut again, live(t.at, b.clone())));
    assert_eq!(again.digest(), l.digest(), "the digest drifted from the content");
}
/// And no id is in it twice. Counts every id, so not for a run of billions.
fn sound(l: &L) -> Plain {
    canonical(l);
    Plain::of(l)
}
fn both(r: &mut Rng) -> (L, Plain) {
    let (mut l, mut p) = (L::new(), Plain::default());
    for _ in 0..r.below(40) {
        let c = change(r, 2, 12);
        let before = l.digest();
        p.apply(&c);
        let did = l.apply(c);
        assert_eq!(did.changed, l.digest() != before, "changed, and the digest, say the same");
    }
    (l, p)
}

// ── the one operation ──

/// The order in the numbers of the protocol's model (`hop.rs`, revision 3): `live(h, v) = 3h + 1 + v` for a content `v` of
/// two, `done(h) = 3h + 3`, unknown = 0, and its merge is the larger number. Every pair, both ways, through `apply`.
#[test]
fn the_order_is_the_models_and_every_pair_merges_as_it_does() {
    let mut body = [Text("x", 1), Text("y", 1)];
    body.sort_by_key(Body::fingerprint);
    let make = |n: u32| (n > 0).then(|| if n.is_multiple_of(3) { done(0, 5, 1, n / 3 - 1) } else { live(at(0, 5, (n - 1) / 3), body[((n - 1) % 3) as usize].clone()) });
    let model_merge = |a: u32, b: u32| if b > a { b } else { a };
    let store = |n: &[u32]| {
        let mut l = L::new();
        n.iter().filter_map(|n| make(*n)).for_each(|c| set(&mut l, c));
        l
    };
    for a in 0..=15 {
        for b in 0..=15 {
            let (want, got) = (store(&[model_merge(a, b)]), store(&[a, b]));
            assert_eq!((got.value(id(0, 5)), got.digest()), (want.value(id(0, 5)), want.digest()), "{a} then {b}");
            assert_eq!(a.cmp(&b), store(&[a]).value(id(0, 5)).cmp(&store(&[b]).value(id(0, 5))), "{a} against {b}");
        }
    }
}

#[test]
fn a_ledger_agrees_with_the_plain_rule_on_20_000_pairs_of_stores() {
    let mut r = Rng(1);
    for round in 0..20_000 {
        let ((mut a, mut pa), (b, pb)) = (both(&mut r), both(&mut r));
        assert_eq!((sound(&a), sound(&b)), (pa.clone(), pb.clone()), "round {round}");
        for (t, body) in b.live() {
            let c = live(t.at, body.clone());
            pa.apply(&c);
            let _ = a.apply(c);
        }
        for run in b.done() {
            pa.apply(&Change::Done(run));
            let _ = a.apply(Change::Done(run));
        }
        assert_eq!(sound(&a), pa, "round {round}, merged");
        for (id, v) in &pb.0 {
            assert!(a.value(*id) >= Some(*v), "a merge lowers nothing");
        }
    }
}

#[test]
fn the_order_in_which_changes_arrive_and_their_repetition_do_not_matter() {
    let mut r = Rng(2);
    for round in 0..3_000 {
        let mut all: Vec<Change<Text>> = (0..12).map(|_| change(&mut r, 2, 8)).collect();
        let run = |all: &[Change<Text>]| {
            let mut l = L::new();
            all.iter().for_each(|c| set(&mut l, c.clone()));
            (Plain::of(&l), l.digest())
        };
        let want = run(&all);
        all.extend_from_within(3..7);
        for k in (1..all.len()).rev() {
            all.swap(k, r.below(k as u64 + 1) as usize);
        }
        assert_eq!(run(&all), want, "round {round}");
    }
}

#[test]
fn an_advance_passes_a_completion_of_the_hop_before_it_and_not_of_its_own() {
    let mut l = L::new();
    let _ = l.apply(done(0, 4, 3, 0)); // 4, 5 and 6 done at hop 0
    let up = l.apply(live(at(0, 5, 1), Text("next", 4)));
    assert!(up.changed && up.ticket.is_some_and(|t| t.at == at(0, 5, 1)) && up.conflict.is_none());
    assert_eq!((l.done_runs(), l.live_len()), (2, 1), "the run parts around the item");
    assert!(!l.apply(done(0, 0, 10, 0)).ended.gt(&0), "done at hop 0 does not end an item at hop 1");
    assert_eq!(l.apply(done(0, 5, 1, 1)).ended, 1);
    assert!(!l.apply(live(at(0, 5, 1), Text("next", 4))).changed, "done stands above every content of its hop");
    assert_eq!(l.body(at(0, 5, 1)), None);
}

#[test]
fn of_two_contents_at_one_hop_the_same_one_stands_everywhere_and_the_other_is_reported() {
    let (x, y) = (Text("x", 1), Text("y", 1));
    let (low, high) = if x.fingerprint() < y.fingerprint() { (x, y) } else { (y, x) };
    let want = Conflict { at: at(0, 1, 2), kept: high.fingerprint(), dropped: low.fingerprint() };
    for (first, second, changes) in [(&low, &high, true), (&high, &low, false)] {
        let mut l = L::new();
        let _ = l.apply(live(at(0, 1, 2), first.clone()));
        let met = l.apply(live(at(0, 1, 2), second.clone()));
        assert_eq!((met.conflict, met.changed, met.ticket.is_some()), (Some(want), changes, changes));
        assert_eq!(l.body(at(0, 1, 2)), Some(&high));
        assert_eq!(l.apply(live(at(0, 1, 2), high.clone())), Applied::default(), "the same content again is no conflict");
    }
}

#[test]
fn a_fingerprint_tells_the_parts_of_a_content_apart() {
    let of = |p: &[&str]| Fingerprint::of(&p.iter().map(|s| s.as_bytes()).collect::<Vec<_>>());
    assert_eq!(of(&["ab", "c"]), of(&["ab", "c"]));
    let all = [of(&["ab", "c"]), of(&["a", "bc"]), of(&["abc"]), of(&["ab", "c", ""]), of(&["c", "ab"])];
    assert_eq!(all.iter().collect::<std::collections::HashSet<_>>().len(), all.len());
    // these two are the same bytes to a hash whose lengths wrap at 16 bits
    let zeros = "\0".repeat(65_536);
    assert_ne!(of(&[&zeros, ""]), of(&["", &zeros]));
    // pinned: a store and its log, or two releases, must agree on it
    assert_eq!(all[0].0, FINGERPRINT_AB_C);
}

// ── completed runs ──

#[test]
fn a_run_stays_in_its_term() {
    assert!(Run::new(id(0, 7), 0, 0).is_none(), "an empty run");
    assert!(Run::new(id(0, LAST_COUNTER), 1, 0).is_some());
    assert!(Run::new(id(0, LAST_COUNTER), 2, 0).is_none() && Run::new(id(0, 1), u32::MAX, 0).is_none());
    // the last id of a term and the first of the next are neighbours in order and never one run
    let mut l = L::new();
    let next = ItemId::from_u128((id(0, LAST_COUNTER).to_u128() >> 32 << 32) + (1 << 32)).unwrap();
    let _ = l.apply(Change::Done(Run::one(ItemRef { id: id(0, LAST_COUNTER), hop: 0 })));
    let _ = l.apply(Change::Done(Run::one(ItemRef { id: next, hop: 0 })));
    assert_eq!(l.done_runs(), 2);
    sound(&l);
}

/// Two pipelines in one space end at different hops. The runs grow with the items, and an item that finished on one side
/// of a split and advanced on the other still goes on, however many completions came between.
#[test]
fn completions_at_many_hops_grow_the_gauge_and_lose_no_advance() {
    let (mut a, old) = (L::new(), at(0, 500, 0));
    let _ = a.apply(live(old, Text("old", 1)));
    let ends = |c: u32| if c.is_multiple_of(2) { 0 } else { 3 };
    for c in (0..5_000).filter(|c| *c != 500) {
        assert!(a.apply(done(0, c, 1, ends(c))).changed, "a completion is never refused for the number of runs");
    }
    assert_eq!(a.done_runs(), 4_999, "one run for each: the neighbours differ");
    let mut b = a.clone();
    let _ = b.apply(live(ItemRef { hop: 1, ..old }, Text("advanced", 1)));
    let _ = a.apply(done(0, 500, 1, 0));
    for c in 5_000..80_000 {
        let _ = a.apply(done(0, c, 1, ends(c)));
    }
    assert!(a.done_runs() > DONE_RUNS_WARN);
    assert!(a.apply(live(ItemRef { hop: 1, ..old }, Text("advanced", 1))).changed, "the advance a caller was told is accepted stands");
    assert!(a.apply(live(at(1, 0, 0), Text("new", 1))).changed, "and new work is taken");
    let mut one = L::new();
    (0..5_000).for_each(|c| set(&mut one, done(0, c, 1, 3)));
    assert_eq!(one.done_runs(), 1, "one last stage: one run, however many");
}

// ── what a store refuses ──

#[test]
fn an_item_of_a_term_dated_far_ahead_is_taken_and_its_completions_are_refused() {
    let far = Term::dated(NOW + FAR_AHEAD_MS + HOUR, None, 1);
    let run = Run::new(ItemId::new(far, 0).unwrap(), 10, 0).unwrap();
    let mut l = L::new();
    assert_eq!(l.admit(run, &HONEST), Admitted { take: vec![], refused: true });
    let near = Run::new(ItemId::new(Term::dated(NOW + FAR_AHEAD_MS, None, 1), 0).unwrap(), 10, 0).unwrap();
    assert_eq!(l.admit(near, &HONEST), Admitted { take: vec![near], refused: false }, "to the hour, not past it");
    // items are taken whatever their date; what is held live can still be finished, or finished work is offered again
    for c in [2, 3, 7] {
        assert!(l.apply(live(ItemRef { id: ItemId::new(far, c).unwrap(), hop: 0 }, Text("w", 1))).changed);
    }
    let judged = l.admit(run, &HONEST);
    let runs: Vec<(u32, u32)> = judged.take.iter().map(|r| (r.first().counter(), r.count())).collect();
    assert_eq!((runs, judged.refused), (vec![(2, 2), (7, 1)], true));
    judged.take.into_iter().for_each(|r| set(&mut l, Change::Done(r)));
    assert_eq!(l.live_len(), 0);
}

/// Terms are not forgotten. At the bound a term that is new here is not remembered for another store's sake; one that is
/// known, this store's own, and any item held live go on as before.
#[test]
fn at_the_bound_of_terms_only_the_completions_of_a_new_one_are_refused() {
    let mut l = L::new();
    let one = |t: u64| Run::one(at(t, 0, 0));
    for t in 0..TERMS_KNOWN as u64 - 1 {
        set(&mut l, Change::Done(one(t)));
    }
    let own = IdSource::new(term(900_000));
    let judge = Judge { now_ms: NOW, own: Some(&own) };
    assert!(!l.admit(one(500_000), &HONEST).refused, "one place is left");
    set(&mut l, Change::Done(one(500_000)));
    assert_eq!(l.terms_known(), TERMS_KNOWN);
    assert_eq!(l.admit(one(500_001), &HONEST), Admitted { take: vec![], refused: true });
    assert!(!l.admit(Run::one(at(7, 9, 0)), &HONEST).refused, "a term that is known");
    let mut mine = own.clone();
    let first = Run::one(ItemRef { id: mine.issue().unwrap(), hop: 0 });
    assert!(!l.admit(first, &Judge { own: Some(&mine), ..judge }).refused, "this store's own term");
    assert!(l.apply(live(at(500_002, 0, 0), Text("w", 1))).changed, "an item of a new term is taken");
    assert_eq!(l.admit(Run::new(id(500_002, 0), 3, 0).unwrap(), &HONEST), Admitted { take: vec![one(500_002)], refused: true }, "and finished");
    // a run that parts, joins or goes leaves the count right
    for (c, terms) in [(done(3, 0, 5, 0), 0), (live(at(3, 2, 1), Text("up", 1)), 0), (done(3, 0, 5, 1), 0), (live(at(4, 0, 1), Text("up", 1)), 1)] {
        set(&mut l, c);
        assert_eq!(l.terms_known(), TERMS_KNOWN - terms);
    }
}

#[test]
fn a_completion_of_an_id_this_store_has_not_issued_yet_is_refused() {
    let mut own = IdSource::new(term(0));
    let first = own.issue().unwrap();
    let l = L::new();
    let judge = Judge { now_ms: NOW, own: Some(&own) };
    assert!(!l.admit(Run::new(first, 1, 0).unwrap(), &judge).refused);
    assert_eq!(l.admit(Run::new(first, 2, 0).unwrap(), &judge), Admitted { take: vec![], refused: true }, "or the next put would be done before it is made");
    assert!(!l.admit(Run::new(id(1, 0), 9, 0).unwrap(), &judge).refused, "another store's ids are its own business");
}

// ── pages ──

/// Walk a whole pass of `a` over `b`, carrying each message out; the largest message of each side.
fn walk(a: &mut L, b: &mut L, judge: [&Judge<'_>; 2], limits: &Limits) -> (Pass, usize, usize) {
    let (mut pass, mut most, mut asks) = (Pass::new(), 0, 0);
    while let Some(ask) = pass.ask(a, limits) {
        asks += 1;
        assert!(asks < 10_000, "a pass that does not get on");
        let (answer, changes) = b.answer(&ask, judge[1], limits);
        assert!(ask.live.len() + ask.done.len() <= limits.entries && answer.live.len() + answer.done.len() <= limits.entries);
        assert!(answer.live.len() <= 1 || answer.live.iter().map(|x| x.1.size()).sum::<usize>() <= limits.bytes);
        most = most.max(ask.size()).max(answer.size());
        changes.into_iter().for_each(|c| assert!(b.apply(c).changed));
        let step = pass.take(a, &ask, answer, judge[0], limits).unwrap();
        step.changes.into_iter().for_each(|c| assert!(a.apply(c).changed));
        for message in step.send {
            let size = |c: &Change<Text>| if let Change::Live { body, .. } = c { body.size() } else { 0 };
            assert!(message.len() <= limits.entries && (message.len() == 1 || message.iter().map(size).sum::<usize>() <= limits.bytes));
            message.into_iter().for_each(|c| assert!(b.apply(c).changed));
        }
    }
    (pass, most, asks)
}

#[test]
fn one_pass_makes_two_stores_equal_and_the_next_ends_with_nothing_moved() {
    let mut r = Rng(3);
    for round in 0..20_000 {
        let ((mut a, pa), (mut b, pb)) = (both(&mut r), both(&mut r));
        let mut want = pa.clone();
        pb.0.iter().for_each(|(id, v)| {
            let e = want.0.entry(*id).or_insert(*v);
            *e = (*e).max(*v);
        });
        let limits = Limits { entries: 1 + r.below(4) as usize, bytes: 1 + r.below(12) as usize };
        let equal = a.digest() == b.digest();
        let (pass, most, _) = walk(&mut a, &mut b, [&HONEST; 2], &limits);
        assert_eq!((sound(&a), sound(&b)), (want.clone(), want), "round {round}");
        assert_eq!(a.digest(), b.digest());
        assert_eq!(pass.ended(), equal, "a pass that moved something has not ended, one that moved nothing has");
        assert!(most <= ENTRY_BYTES * (1 + 2 * limits.entries) + limits.bytes.max(9), "round {round}: {most}");
        assert!(walk(&mut a, &mut b, [&HONEST; 2], &limits).0.ended());
    }
}

/// A store of 100,000 items asks an empty one: neither side may send what does not fit, whoever holds the items.
#[test]
fn both_sides_cut_a_page() {
    let mut full = L::new();
    (0..100_000).for_each(|c| set(&mut full, live(at(0, c, 0), Text("item", 100))));
    let limits = Limits::default();
    for (mut a, mut b) in [(full.clone(), L::new()), (L::new(), full.clone())] {
        let (_, most, asks) = walk(&mut a, &mut b, [&HONEST; 2], &limits);
        assert!(most <= limits.bytes + ENTRY_BYTES * (1 + 2 * limits.entries), "{most} bytes in one message");
        assert_eq!((a.live_len(), b.live_len(), asks), (100_000, 100_000, 25));
    }
}

/// A link too slow for a page: the asking store asks again for less, and the answer is cut to what was asked for, though
/// the answering store would send more. The pass goes on from where it was.
#[test]
fn a_store_that_asks_for_smaller_pages_gets_them_in_the_middle_of_a_pass() {
    let (mut a, mut b) = (L::new(), L::new());
    (0..64).for_each(|c| set(&mut b, live(at(0, c, 0), Text("item", 10))));
    let (mut pass, mut limits) = (Pass::new(), Limits { entries: 32, bytes: 320 });
    let mut got = Vec::new();
    while let Some(lost) = pass.ask(&a, &limits) {
        let _ = b.answer(&lost, &HONEST, &Limits::default()); // it did not arrive in time
        limits = Limits { entries: (limits.entries / 2).max(1), bytes: limits.bytes / 2 };
        let Some(ask) = pass.ask(&a, &limits) else { break };
        assert_eq!(ask.from, lost.from);
        let (answer, _) = b.answer(&ask, &HONEST, &Limits::default());
        got.push(answer.live.len());
        let step = pass.take(&a, &ask, answer, &HONEST, &limits).unwrap();
        step.changes.into_iter().for_each(|c| set(&mut a, c));
    }
    assert_eq!((&got[..5], a.live_len()), (&[16, 8, 4, 2, 1][..], 64), "down to one item at a time, and to the end");
}

/// An item larger than a page still moves, alone in its message.
#[test]
fn an_item_larger_than_a_page_moves_alone() {
    let limits = Limits { entries: 8, bytes: 100 };
    let mut full = L::new();
    [30, 5_000, 30, 5_000].iter().enumerate().for_each(|(c, size)| set(&mut full, live(at(0, c as u32, 0), Text("item", *size))));
    for (mut a, mut b) in [(full.clone(), L::new()), (L::new(), full.clone())] {
        walk(&mut a, &mut b, [&HONEST; 2], &limits);
        assert_eq!((a.live_len(), b.live_len()), (4, 4));
    }
}

/// A store whose clock ran ahead completes its own items; the other refuses to remember them. The two never become equal,
/// and the pass still ends and says how many it left.
#[test]
fn a_pass_ends_though_the_other_side_refuses_completions_and_counts_them() {
    let far = Term::dated(NOW + 40 * 24 * HOUR, None, 1);
    let mut ahead = L::new();
    let _ = ahead.apply(Change::Done(Run::new(ItemId::new(far, 0).unwrap(), 5, 0).unwrap()));
    let _ = ahead.apply(live(ItemRef { id: ItemId::new(far, 9).unwrap(), hop: 0 }, Text("live", 1)));
    let its_own = Judge { now_ms: NOW + 40 * 24 * HOUR, own: None };
    let limits = Limits { entries: 2, bytes: 100 };
    let (mut other, mut asks_first) = (L::new(), L::new());
    assert!(!walk(&mut ahead, &mut other, [&its_own, &HONEST], &limits).0.ended());
    assert!(!walk(&mut asks_first, &mut ahead, [&HONEST, &its_own], &limits).0.ended());
    assert_eq!((other.live_len(), asks_first.live_len()), (1, 1), "the item is taken, whoever asks");
    let (pass, ..) = walk(&mut ahead, &mut other, [&its_own, &HONEST], &limits);
    assert_eq!((pass.ended(), pass.refused()), (true, (0, 1)));
    let (pass, ..) = walk(&mut other, &mut ahead, [&HONEST, &its_own], &limits);
    assert_eq!((pass.ended(), pass.refused()), (true, (1, 0)), "and when the refusing store asks");
}

#[test]
fn an_answer_outside_what_was_asked_is_refused_and_moves_nothing() {
    let mut a = L::new();
    (0..6).for_each(|c| set(&mut a, live(at(0, c, 0), Text("item", 1))));
    let limits = Limits { entries: 3, bytes: 100 };
    let mut pass = Pass::new();
    let ask = pass.ask(&a, &limits).unwrap();
    assert_eq!(ask.to, Some(id(0, 3)));
    let answer = |to| Answer { to, live: vec![], done: vec![Run::new(id(0, 0), 6, 7).unwrap()], want: vec![at(0, 5, 0)], took: 0, refused: 0 };
    for to in [Some(ItemId::FIRST), Some(id(0, 4)), None] {
        assert_eq!(pass.take(&a, &ask, answer(to), &HONEST, &limits).unwrap_err(), PageError::Range, "{to:?}");
    }
    let step = pass.take(&a, &ask, answer(Some(id(0, 2))), &HONEST, &limits).unwrap();
    assert_eq!(step.changes, vec![done(0, 0, 2, 7)], "a run is cut to the range the answer speaks of");
    assert!(step.send.is_empty(), "an item outside it is not sent");
    assert_eq!(pass.ask(&a, &limits).unwrap().from, id(0, 2));
}

/// A question comes from another node: whatever it says, it is answered, and the asker's own check refuses the answer.
#[test]
fn a_question_whose_range_is_empty_or_backwards_is_answered_with_nothing() {
    let mut b = L::new();
    (0..6).for_each(|c| set(&mut b, live(at(0, c, 0), Text("item", 1))));
    set(&mut b, done(1, 0, 9, 0));
    for (from, to) in [(id(0, 4), id(0, 2)), (id(0, 3), id(0, 3)), (id(1, 5), id(0, 0)), (id(1, 5), id(1, 5))] {
        let ask = Ask { from, to: Some(to), limits: Limits::default(), live: vec![Ticket { at: at(0, 3, 9), print: Fingerprint([1; 16]) }], done: vec![Run::new(id(0, 0), 6, 7).unwrap()] };
        let (answer, changes) = b.answer(&ask, &HONEST, &Limits::default());
        assert_eq!((answer.live.len(), answer.done.len(), answer.want.len(), changes.len()), (0, 0, 0, 0), "{from} to {to}");
        assert_eq!(Pass::new().take(&b, &ask, answer, &HONEST, &Limits::default()).unwrap_err(), PageError::Range);
    }
}

/// Any question and any answer, well formed or not: nothing panics, and an answer stays within its page.
#[test]
fn whatever_another_node_sends_nothing_panics_and_a_page_stays_bounded() {
    let mut r = Rng(5);
    let ends = [0, 1, 2, 3, 4, 5, LAST_COUNTER - 1, LAST_COUNTER];
    for _ in 0..20_000 {
        let ids: Vec<ItemId> = (0..24).map(|_| id(r.below(3), ends[r.below(8) as usize])).collect();
        let mut hop = |k: usize| ItemRef { id: ids[k], hop: r.below(4) as u32 };
        let (items, asked, sent): (Vec<_>, Vec<_>, Vec<_>) = ((0..4).map(&mut hop).collect(), (14..18).map(&mut hop).collect(), (20..23).map(&mut hop).collect());
        let mut l = L::new();
        items.into_iter().for_each(|at| set(&mut l, live(at, Text("x", at.hop as usize))));
        let mut runs: Vec<Run> = (4..12).filter_map(|k| Run::new(ids[k], if r.below(9) == 0 { u32::MAX - 9 } else { 1 + r.below(5) as u32 }, r.below(3) as u32)).collect();
        runs.split_off(runs.len() / 2).into_iter().for_each(|run| set(&mut l, Change::Done(run)));
        let own = IdSource::new(ids[0].term());
        let judge = Judge { now_ms: NOW, own: (r.below(2) == 0).then_some(&own) };
        let limits = Limits { entries: r.below(4) as usize, bytes: r.below(9) as usize };
        let asks_for = Limits { entries: r.below(3) as usize, bytes: r.below(9) as usize };
        let mut to = |k: usize| (r.below(4) > 0).then(|| ids[k]);
        let ask = Ask { from: ids[12], to: to(13), limits: asks_for, live: asked.iter().map(|at| Ticket { at: *at, print: Fingerprint([9; 16]) }).collect(), done: runs.clone() };
        let (answer, changes) = l.answer(&ask, &judge, &limits);
        assert!(answer.live.len() + answer.done.len() <= limits.entries.max(1));
        let bad = Answer { to: to(19), live: sent.into_iter().map(|at| (at, Text("y", 3))).collect(), done: runs, want: asked, took: u32::MAX, refused: u32::MAX };
        let mine = l.ask(ids[12], ask.to, &limits);
        let step = Pass::new().take(&l, &mine, bad, &judge, &limits).map_or(vec![], |s| s.changes);
        changes.into_iter().chain(step).for_each(|c| set(&mut l, c));
        canonical(&l);
    }
}

/// The pages say that an item went on only by bringing it. A store never gives up a copy for a word about another.
#[test]
fn a_page_never_ends_an_item_that_is_live_further_on() {
    let (mut old, mut new) = (L::new(), L::new());
    let _ = old.apply(live(at(0, 1, 0), Text("first", 1)));
    let _ = new.apply(live(at(0, 1, 2), Text("third", 1)));
    let ask = old.ask(ItemId::FIRST, None, &Limits::default());
    let (answer, changes) = new.answer(&ask, &HONEST, &Limits::default());
    assert_eq!((answer.live.len(), answer.done.len(), changes.len()), (1, 0, 0));
    walk(&mut old, &mut new, [&HONEST; 2], &Limits::default());
    assert_eq!(old.body(at(0, 1, 2)), Some(&Text("third", 1)));
}

// ── names ──

#[test]
fn a_name_reads_back_and_no_second_spelling_does() {
    let a = at(3, 41, 7);
    assert_eq!(a.to_string().parse(), Ok(a));
    assert_eq!(a.id.to_string().len(), 32);
    assert_eq!(ItemId::from_u128(a.id.to_u128()), Some(a.id));
    let good = a.id.to_string();
    let upper = format!("0000000000ab{}", &good[12..]).to_uppercase();
    for bad in ["", ".", "7", &good[1..], &format!("0{good}"), &format!("+{}", &good[1..]), &format!(" {}", &good[1..]), &upper, "ffffffffffffffffffffffffffffffff", "é00000000000000000000000000000"] {
        assert_eq!(bad.parse::<ItemId>(), Err(IdParseError), "{bad:?}");
        assert_eq!(format!("{bad}.0").parse::<ItemRef>(), Err(IdParseError), "{bad:?}");
    }
    for hop in ["", "01", "+1", "-1", " 1", "1 ", "1.0", "4294967296", "0x1", "١"] {
        assert_eq!(format!("{good}.{hop}").parse::<ItemRef>(), Err(IdParseError), "{hop:?}");
    }
    assert_eq!(good.parse::<ItemRef>(), Err(IdParseError), "an id without its hop is not an item");
    assert_eq!(format!("{good}.4294967295").parse::<ItemRef>().unwrap().next(), None);
}

#[test]
fn names_sort_as_their_text_and_by_date_then_counter() {
    let ids = [id(0, 9), id(0, 10), id(1, 0), id(300, 2)];
    assert!(ids.windows(2).all(|w| w[0] < w[1] && w[0].to_string() < w[1].to_string()));
    assert_eq!(ids[3].term().date_ms(), NOW + 300);
}

#[test]
fn a_term_is_dated_after_the_newest_one_known_unless_that_is_far_ahead() {
    let newest = Term::dated(NOW, None, 5);
    let back = Term::dated(NOW - HOUR, Some(newest), 0);
    assert!(back > newest, "a clock an hour back: later work still sorts after earlier work");
    assert_eq!(Term::dated(NOW + HOUR, Some(newest), 0).date_ms(), NOW + HOUR);
    // a forged term as far ahead as others accept: the next honest one is not dated past what they accept
    let forged = Term::dated(NOW + FAR_AHEAD_MS, None, 0);
    assert_eq!(Term::dated(NOW, Some(forged), 0).date_ms(), NOW);
    assert_eq!(Term::dated(u64::MAX, None, u64::MAX).date_ms(), (1 << 48) - 1, "and it never leaves its bits");
}

/// Two stores open from logs of one earlier life, or a mirror restarts beside a primary it cannot hear. Each draws a term
/// of its own, so new work never has an id that other work has.
#[test]
fn two_openings_of_one_history_issue_no_id_twice() {
    let earlier = Term::draw("10.0.0.1:7000", None);
    let newest = Some(earlier);
    let mut seen = std::collections::HashSet::new();
    for node in ["10.0.0.1:7000", "10.0.0.2:7000"] {
        for _ in 0..200 {
            let mut ids = IdSource::new(Term::draw(node, newest));
            assert!(ids.term() > earlier && seen.insert(ids.issue().unwrap()) && seen.insert(ids.issue().unwrap()));
        }
    }
}

#[test]
fn two_nodes_whose_generators_agree_draw_different_terms() {
    assert_ne!(Term::mixed("10.0.0.1:7000", 7), Term::mixed("10.0.0.2:7000", 7));
    assert_ne!(Term::mixed("10.0.0.1:7000", 7), Term::mixed("10.0.0.1:7000", 8));
}

#[test]
fn a_source_ends_with_its_term_and_steps_over_an_id_from_elsewhere() {
    let mut ids = IdSource::new(term(0));
    assert_eq!(ids.issue().map(ItemId::counter), Some(0));
    ids.step_over(id(1, 900));
    assert_eq!(ids.issue().map(ItemId::counter), Some(1), "another term's id changes nothing");
    ids.step_over(id(0, 40));
    assert!(ids.has_issued(id(0, 40)) && !ids.has_issued(id(0, 41)) && !ids.has_issued(id(1, 0)));
    assert_eq!(ids.issue().map(ItemId::counter), Some(41));
    ids.step_over(id(0, LAST_COUNTER));
    assert_eq!(ids.issue(), None, "the next id needs a new term");
}

// ── lanes ──

#[test]
fn a_lane_serves_in_order_of_arrival_a_page_in_id_order_and_an_opened_store_by_first_put() {
    let mut l = L::new();
    let mut put = |c, hop| l.apply(live(at(0, c, hop), Text("item", 1))).ticket.unwrap();
    let (t5, t1, t9, t2, t3) = (put(5, 0), put(1, 4), put(9, 0), put(2, 0), put(3, 0));
    let mut lane = Lane::default();
    lane.arrive(t5);
    lane.arrive(t1);
    lane.join([t9, t2]);
    lane.arrive(t3);
    let order = |lane: &mut Lane| std::iter::from_fn(|| lane.next(|_| true)).map(|t| t.at.id.counter()).collect::<Vec<_>>();
    assert_eq!(order(&mut lane.clone()), [5, 1, 2, 9, 3]);
    let first = lane.next(|_| true).unwrap();
    lane.put_back(first);
    assert_eq!(order(&mut lane), [5, 1, 2, 9, 3], "a failed hand-off keeps its place");
    assert_eq!(order(&mut Lane::in_id_order(l.live().map(|x| x.0))), [1, 2, 3, 5, 9], "item 1 has advanced four times and is still first");
}

#[test]
fn a_ticket_whose_item_went_on_was_finished_or_was_replaced_is_passed_over() {
    let mut l = L::new();
    let (x, y) = (Text("x", 1), Text("y", 1));
    let (low, high) = if x.fingerprint() < y.fingerprint() { (x, y) } else { (y, x) };
    let mut lane = Lane::default();
    for c in 0..4 {
        lane.arrive(l.apply(live(at(0, c, 0), low.clone())).ticket.unwrap());
    }
    lane.arrive(l.apply(live(at(0, 0, 1), low.clone())).ticket.unwrap()); // went on
    assert_eq!(l.apply(done(0, 1, 1, 0)).ended, 1); // finished
    lane.arrive(l.apply(live(at(0, 2, 0), high)).ticket.unwrap()); // replaced
    assert_eq!(lane.tickets(), 6);
    let got: Vec<ItemRef> = std::iter::from_fn(|| lane.next(|t| l.value(t.at.id) == Some(t.value()))).map(|t| t.at).collect();
    assert_eq!(got, [at(0, 3, 0), at(0, 0, 1), at(0, 2, 0)], "each live item once");
}
