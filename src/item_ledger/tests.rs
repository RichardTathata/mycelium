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
/// The life of the store that judges, where a test has only one to speak of.
static OWN: std::sync::LazyLock<IdSource> = std::sync::LazyLock::new(|| IdSource::for_test(Term::for_test(NOW, None, 0xFACE)));
fn honest() -> Judge<'static> {
    Judge::new(NOW, &OWN)
}
/// To the last id there can be.
fn new_pass() -> Pass {
    Pass::new(OWN.term(), ItemId::from_u128(u128::MAX - 1), &[])
}
const HEAD: usize = ENTRY_BYTES;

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
    Term::for_test(NOW + n, None, n)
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
    assert!(l.apply(done(0, 0, 10, 0)).ended.is_empty(), "done at hop 0 does not end an item at hop 1");
    assert_eq!(l.apply(done(0, 5, 1, 1)).ended.len(), 1);
    assert!(!l.apply(live(at(0, 5, 1), Text("next", 4))).changed, "done stands above every content of its hop");
    assert_eq!(l.body(at(0, 5, 1)), None);
    set(&mut l, live(at(0, 5, 3), Text("later", 4)));
    assert_eq!((l.body(at(0, 5, 2)), l.body(at(0, 5, 3)).is_some()), (None, true), "a body is that of its hop only");
}

#[test]
fn the_newest_term_is_that_of_an_item_or_of_a_completion() {
    let mut l = L::new();
    assert_eq!(l.newest_term(), None);
    set(&mut l, done(3, 0, 1, 0));
    assert_eq!(l.newest_term(), Some(term(3)));
    set(&mut l, live(at(7, 0, 0), Text("item", 1)));
    assert_eq!(l.newest_term(), Some(term(7)));
    set(&mut l, done(9, 0, 1, 0));
    assert_eq!(l.newest_term(), Some(term(9)));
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
    let far = Term::for_test(NOW + FAR_AHEAD_MS + HOUR, None, 1);
    let run = Run::new(ItemId::new(far, 0).unwrap(), 10, 0).unwrap();
    let mut l = L::new();
    assert_eq!(l.admit(run, &honest()), Admitted { take: vec![], refused: true });
    let near = Run::new(ItemId::new(Term::for_test(NOW + FAR_AHEAD_MS, None, 1), 0).unwrap(), 10, 0).unwrap();
    assert_eq!(l.admit(near, &honest()), Admitted { take: vec![near], refused: false }, "to the hour, not past it");
    let mut held = L::new();
    (0..10).filter(|c| c % 2 == 0).for_each(|c| set(&mut held, Change::Done(Run::new(ItemId::new(near.first().term(), c).unwrap(), 1, 5).unwrap())));
    assert_eq!(held.admit(near, &honest()).take, [near], "one run as it came, not one for each gap");
    // items are taken whatever their date; what is held live can still be finished, or finished work is offered again
    for c in [2, 3, 7] {
        assert!(l.apply(live(ItemRef { id: ItemId::new(far, c).unwrap(), hop: 0 }, Text("w", 1))).changed);
    }
    let judged = l.admit(run, &honest());
    let runs: Vec<(u32, u32)> = judged.take.iter().map(|r| (r.first().counter(), r.count())).collect();
    assert_eq!((runs, judged.refused), (vec![(2, 2), (7, 1)], true));
    assert!(!l.admit(Run::new(ItemId::new(far, 2).unwrap(), 2, 0).unwrap(), &honest()).refused, "nothing of it is refused where all of it is held");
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
    let mut own = IdSource::for_test(term(900_000));
    let _ = own.issue();
    let judge = Judge { now_ms: NOW, own: &own };
    assert!(!l.admit(one(500_000), &honest()).refused, "one place is left");
    set(&mut l, Change::Done(one(500_000)));
    assert_eq!(l.terms_known(), TERMS_KNOWN);
    assert_eq!(l.admit(one(500_001), &honest()), Admitted { take: vec![], refused: true });
    assert!(!l.admit(Run::one(at(7, 9, 0)), &honest()).refused, "a term that is known");
    assert!(!l.admit(one(900_000), &judge).refused, "this store's own term");
    assert!(l.apply(live(at(500_002, 0, 0), Text("w", 1))).changed, "an item of a new term is taken");
    assert_eq!(l.admit(Run::new(id(500_002, 0), 3, 0).unwrap(), &honest()), Admitted { take: vec![one(500_002)], refused: true }, "and finished");
    // a run that parts, joins or goes leaves the count right
    for (c, terms) in [(done(3, 0, 5, 0), 0), (live(at(3, 2, 1), Text("up", 1)), 0), (done(3, 0, 5, 1), 0), (live(at(4, 0, 1), Text("up", 1)), 1)] {
        set(&mut l, c);
        assert_eq!(l.terms_known(), TERMS_KNOWN - terms);
    }
}

/// The bound is on what is remembered for items this store never had: an item is always taken, and always finished.
#[test]
fn an_item_and_its_completion_pass_the_bound_of_terms() {
    let mut l = L::new();
    for t in 0..TERMS_KNOWN as u64 + 10 {
        for c in [live(at(t, 0, 0), Text("w", 1)), Change::Done(Run::one(at(t, 0, 0)))] {
            let got = l.receive(vec![c], &honest()).unwrap();
            assert_eq!(got.ack.refused, 0);
            got.take.into_iter().for_each(|c| set(&mut l, c));
        }
    }
    assert_eq!((l.terms_known(), l.live_len()), (TERMS_KNOWN + 10, 0));
}

#[test]
fn an_alarm_rings_at_its_level_and_at_each_doubling() {
    let mut a = ledger::Alarm::at(10);
    let rung: Vec<usize> = (0..100).filter(|n| a.rings(*n)).collect();
    assert_eq!(rung, [10, 20, 40, 80]);
    assert_eq!((a.rings(1_000), a.rings(1_100), a.rings(1_280)), (true, false, true), "and a jump rings once");
}

#[test]
fn a_completion_of_an_id_this_store_has_not_issued_yet_is_refused() {
    let mut own = IdSource::for_test(term(0));
    let first = own.issue().unwrap();
    let l = L::new();
    let judge = Judge { now_ms: NOW, own: &own };
    assert!(!l.admit(Run::new(first, 1, 0).unwrap(), &judge).refused);
    assert_eq!(l.admit(Run::new(first, 2, 0).unwrap(), &judge), Admitted { take: vec![], refused: true }, "or the next put would be done before it is made");
    assert!(!l.admit(Run::new(id(1, 0), 9, 0).unwrap(), &judge).refused, "another store's ids are its own business");
}

// ── pages ──

fn size(c: &Change<Text>) -> usize {
    ENTRY_BYTES + if let Change::Live { body, .. } = c { body.size() } else { 0 }
}

/// Walk a whole pass of `a` over `b`, carrying each message out; the largest message of each side, and the questions.
fn walk(a: &mut L, b: &mut L, judge: [&Judge<'_>; 2], limits: &Limits) -> (Pass, usize, usize) {
    let (mut pass, mut most, mut asks) = (Pass::new(judge[1].own.term(), a.newest().max(b.newest()), &[]), 0, 0);
    while let Some(ask) = pass.ask(a, limits) {
        asks += 1;
        assert!(asks < 10_000, "a pass that does not get on");
        let (answer, changes) = b.answer(&ask, judge[1], limits).unwrap();
        most = most.max(ask.size()).max(answer.size());
        changes.into_iter().for_each(|c| assert!(b.apply(c).changed));
        let step = pass.take(a, &ask, answer, judge[0], limits).unwrap();
        step.changes.into_iter().for_each(|c| assert!(a.apply(c).changed));
        let mut acks = Vec::new();
        for message in step.send {
            assert!(message.len() <= limits.entries);
            most = most.max(HEAD + message.iter().map(size).sum::<usize>());
            let got = b.receive(message, judge[1]).unwrap();
            got.take.into_iter().for_each(|c| assert!(b.apply(c).changed));
            acks.push(got.ack);
        }
        pass.confirm(step.then, &acks).unwrap();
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
        let limits = Limits::new(1 + r.below(4) as usize, r.below(6) as usize * ENTRY_BYTES + r.below(12) as usize);
        let equal = a.digest() == b.digest();
        let (pass, most, _) = walk(&mut a, &mut b, [&honest(); 2], &limits);
        assert_eq!((sound(&a), sound(&b)), (want.clone(), want), "round {round}");
        assert_eq!(a.digest(), b.digest());
        assert_eq!(pass.ended(), equal, "a pass that moved something has not ended, one that moved nothing has");
        // one id at a time at the least: what stands there on both sides, and its content
        assert!(most <= limits.bytes.max(HEAD + 2 * ENTRY_BYTES + 9), "round {round}: {most} of {}", limits.bytes);
        assert!(walk(&mut a, &mut b, [&honest(); 2], &limits).0.ended());
    }
}

/// What a pass promises, while work goes on at both stores between any two of its steps: once it is over, each knows all
/// that the other knew when it began, or something further on. An item that advances or is finished while the page that
/// wants it is on its way is the case that matters: the other store may never have heard of it.
#[test]
fn a_pass_keeps_its_promise_while_items_advance_and_finish_at_both_stores() {
    let mut r = Rng(77);
    let work = |r: &mut Rng, l: &mut L| {
        if r.below(3) == 0 {
            let at = at(0, r.below(4) as u32, 0);
            match l.value(at.id) {
                None => set(l, live(at, Text("a", 1))),
                Some(Value { standing: Standing::Done, .. }) => {}
                Some(Value { hop, .. }) if r.below(2) == 0 => set(l, Change::Done(Run::one(ItemRef { hop, ..at }))),
                Some(Value { hop, .. }) => set(l, live(ItemRef { hop: hop + 1, ..at }, Text("a", 1))),
            }
        }
    };
    for round in 0..60_000 {
        let (mut a, mut b) = (L::new(), L::new());
        for l in [&mut a, &mut b] {
            (0..r.below(5)).for_each(|_| set(l, change(&mut r, 1, 4)));
        }
        let (had_a, had_b, mut pass) = (Plain::of(&a), Plain::of(&b), Pass::new(OWN.term(), a.newest().max(b.newest()), &[]));
        loop {
            let limits = Limits::new(1 + r.below(5) as usize, r.below(5) as usize * ENTRY_BYTES);
            let Some(ask) = pass.ask(&a, &limits) else { break };
            work(&mut r, &mut a);
            work(&mut r, &mut b);
            let (answer, changes) = b.answer(&ask, &honest(), &Limits::default()).unwrap();
            changes.into_iter().for_each(|c| set(&mut b, c));
            work(&mut r, &mut a);
            work(&mut r, &mut b);
            let step = pass.take(&a, &ask, answer, &honest(), &limits).unwrap();
            work(&mut r, &mut a);
            step.changes.into_iter().for_each(|c| set(&mut a, c));
            let mut acks = Vec::new();
            for message in step.send {
                work(&mut r, &mut b);
                let got = b.receive(message, &honest()).unwrap();
                acks.push(got.ack);
                got.take.into_iter().for_each(|c| set(&mut b, c));
            }
            pass.confirm(step.then, &acks).unwrap();
        }
        assert!(had_a.0.iter().all(|(id, v)| b.value(*id) >= Some(*v)), "round {round}: the answering store lacks what the other had");
        assert!(had_b.0.iter().all(|(id, v)| a.value(*id) >= Some(*v)), "round {round}: the asking store lacks what the other had");
    }
}

/// The smallest case of the one above.
#[test]
fn an_item_that_advances_or_finishes_while_it_is_wanted_is_sent_as_it_stands() {
    for (then, sent) in [(live(at(0, 0, 1), Text("next", 1)), live(at(0, 0, 1), Text("next", 1))), (done(0, 0, 1, 0), done(0, 0, 1, 0))] {
        let (mut a, b, pass) = (L::new(), L::new(), new_pass());
        set(&mut a, live(at(0, 0, 0), Text("first", 1)));
        let ask = pass.ask(&a, &Limits::default()).unwrap();
        let (answer, _) = b.answer(&ask, &honest(), &Limits::default()).unwrap();
        assert_eq!(answer.want, [at(0, 0, 0)]);
        set(&mut a, then);
        assert_eq!(pass.take(&a, &ask, answer, &honest(), &Limits::default()).unwrap().send, [[sent]]);
    }
}

/// A step that was not carried out is not confirmed, and the pass asks about the same range again: a refused log append or
/// a lost message cannot make it skip one.
#[test]
fn a_pass_does_not_get_on_until_its_step_is_confirmed() {
    let (mut a, mut b, mut pass) = (L::new(), L::new(), new_pass());
    (0..4).for_each(|c| set(&mut b, live(at(0, c, 0), Text("item", 1))));
    let limits = Limits::new(2, 1_000);
    let step = |pass: &Pass, a: &L| {
        let ask = pass.ask(a, &limits).unwrap();
        let (answer, _) = b.answer(&ask, &honest(), &limits).unwrap();
        pass.take(a, &ask, answer, &honest(), &limits).unwrap()
    };
    let refused = step(&pass, &a); // its changes were never applied
    let again = step(&pass, &a);
    assert_eq!((refused.changes.len(), &refused.changes), (2, &again.changes));
    again.changes.into_iter().for_each(|c| set(&mut a, c));
    pass.confirm(again.then, &[]).unwrap();
    assert_eq!(pass.ask(&a, &limits).unwrap().from, id(0, 2));
    assert_eq!(pass.confirm(refused.then, &[]), Err(PageError::Range), "the step of a range the pass has left does nothing");
    assert_eq!(pass.ask(&a, &limits).unwrap().from, id(0, 2));
}

/// A store of 100,000 items asks an empty one: neither side may send what does not fit, whoever holds the items.
#[test]
fn both_sides_cut_a_page() {
    let mut full = L::new();
    (0..100_000).for_each(|c| set(&mut full, live(at(0, c, 0), Text("item", 100))));
    let limits = Limits::default();
    for (mut a, mut b) in [(full.clone(), L::new()), (L::new(), full.clone())] {
        let (_, most, asks) = walk(&mut a, &mut b, [&honest(); 2], &limits);
        assert!(most <= limits.bytes, "{most} bytes in one message");
        assert_eq!((a.live_len(), b.live_len(), asks), (100_000, 100_000, 25));
    }
}

/// A link too slow for a page: the asking store asks again for less, and both its question and the answer are cut to that,
/// though the answering store would send more. The pass goes on from where it was.
#[test]
fn a_store_that_asks_for_smaller_pages_gets_them_in_the_middle_of_a_pass() {
    let (mut a, mut b) = (L::new(), L::new());
    (0..64).for_each(|c| set(&mut b, live(at(0, c, 0), Text("item", 52))));
    let (mut pass, mut limits, mut got) = (new_pass(), Limits::new(32, 100_000), Vec::new());
    let round = |pass: &mut Pass, a: &mut L, limits: &Limits| {
        let ask = pass.ask(a, limits)?;
        let (answer, _) = b.answer(&ask, &honest(), &Limits::default()).unwrap();
        let (n, step) = (answer.live.len(), pass.take(a, &ask, answer, &honest(), limits).unwrap());
        step.changes.into_iter().for_each(|c| set(a, c));
        pass.confirm(step.then, &[]).unwrap();
        Some(n)
    };
    // fewer entries, then fewer bytes: an item takes 100 with its entry, a message's head 48
    for (entries, bytes) in [(16, 100_000), (8, 100_000), (32, 48 + 500), (32, 48 + 499), (32, 0)] {
        limits = Limits::new(entries, bytes);
        got.extend(round(&mut pass, &mut a, &limits));
    }
    while round(&mut pass, &mut a, &limits).is_some() {}
    assert_eq!((got, a.live_len()), (vec![16, 8, 5, 4, 1], 64), "down to one item at a time, and to the end");
    // the question is cut by bytes too
    assert_eq!(a.live_len(), 64);
    assert_eq!(new_pass().ask(&a, &Limits::new(32, 48 * 6)).unwrap().live.len(), 5);
}

/// The largest item a write door lets in, beside a page full of entries on both sides: it goes alone, and fits a frame.
#[test]
fn the_largest_item_goes_alone_and_fits_a_frame() {
    let (mut a, mut b) = (L::new(), L::new());
    for c in 0..3_000 {
        set(&mut a, live(at(0, 2 * c, 1), Text("up", 1)));
        set(&mut b, live(at(0, 2 * c, 0), Text("old", 1)));
        set(&mut b, done(0, 2 * c + 1, 1, 0));
    }
    set(&mut b, live(at(0, 2_001, 1), Text("large", LARGEST_BODY)));
    set(&mut a, live(at(0, 4_001, 1), Text("large", LARGEST_BODY)));
    let (_, most, _) = walk(&mut a, &mut b, [&honest(); 2], &Limits::default());
    assert!((LARGEST_BODY..=crate::framing::MAX_FRAME_BYTES - 64 * 1024).contains(&most), "{most}");
    assert_eq!(a.digest(), b.digest());
}

/// What a store sends for wanted items: full messages, not one for each.
#[test]
fn wanted_items_are_sent_in_full_messages() {
    let mut a = L::new();
    (0..10).for_each(|c| set(&mut a, live(at(0, c, 0), Text("item", 52))));
    set(&mut a, done(0, 3, 1, 0));
    let sent = |limits: &Limits| a.messages((0..10).map(|c| id(0, c)), limits).iter().map(Vec::len).collect::<Vec<_>>();
    assert_eq!(sent(&Limits::new(100, 48 + 400)), [4, 4, 2], "the finished one takes less");
    assert_eq!(sent(&Limits::new(4, 10_000)), [4, 4, 2]);
    assert_eq!(sent(&Limits::new(0, 0)), [1; 10]);
}

/// A store whose clock ran ahead completes its own items; the other refuses to remember them. The two never become equal,
/// and the pass still ends and says how many it left.
#[test]
fn a_pass_ends_though_the_other_side_refuses_completions_and_counts_them() {
    let far = Term::for_test(NOW + 40 * 24 * HOUR, None, 1);
    let mut ahead = L::new();
    let _ = ahead.apply(Change::Done(Run::new(ItemId::new(far, 0).unwrap(), 5, 0).unwrap()));
    let _ = ahead.apply(live(ItemRef { id: ItemId::new(far, 9).unwrap(), hop: 0 }, Text("live", 1)));
    let its_own = Judge { now_ms: NOW + 40 * 24 * HOUR, own: &OWN };
    let limits = Limits::new(2, 1_000);
    let (mut other, mut asks_first) = (L::new(), L::new());
    assert!(!walk(&mut ahead, &mut other, [&its_own, &honest()], &limits).0.ended());
    assert!(!walk(&mut asks_first, &mut ahead, [&honest(), &its_own], &limits).0.ended());
    assert_eq!((other.live_len(), asks_first.live_len()), (1, 1), "the item is taken, whoever asks");
    let (pass, ..) = walk(&mut ahead, &mut other, [&its_own, &honest()], &limits);
    assert_eq!((pass.ended(), pass.refused()), (true, (0, 1)));
    let (pass, ..) = walk(&mut other, &mut ahead, [&honest(), &its_own], &limits);
    assert_eq!((pass.ended(), pass.refused()), (true, (1, 0)), "and when the refusing store asks");
    // a completion that is refused as it is sent, in place of the item that was wanted, counts too
    let (item, mut a) = (ItemRef { id: ItemId::new(far, 20).unwrap(), hop: 0 }, L::new());
    set(&mut a, live(item, Text("w", 1)));
    let mut pass = new_pass();
    let ask = pass.ask(&a, &limits).unwrap();
    let (answer, _) = L::new().answer(&ask, &honest(), &limits).unwrap();
    set(&mut a, Change::Done(Run::one(item)));
    let mut step = pass.take(&a, &ask, answer, &its_own, &limits).unwrap();
    let got = L::new().receive(step.send.remove(0), &honest()).unwrap();
    assert_eq!((got.take.len(), got.ack.refused), (0, 1));
    pass.confirm(step.then, &[got.ack]).unwrap();
    assert_eq!(pass.refused(), (0, 1));
}

/// Refusal depends on what the store holds, so values that are refused are the exception to *in any order*.
#[test]
fn an_item_that_comes_after_its_refused_completion_is_live() {
    let item = ItemRef { id: ItemId::new(Term::for_test(NOW + 25 * HOUR, None, 1), 0).unwrap(), hop: 0 };
    let come = |order: [Change<Text>; 2]| {
        let mut l = L::new();
        for c in order {
            l.receive(vec![c], &honest()).unwrap().take.into_iter().for_each(|c| set(&mut l, c));
        }
        l.value(item.id).map(|v| v.standing == Standing::Done)
    };
    let (put, finish) = (live(item, Text("w", 1)), Change::Done(Run::one(item)));
    assert_eq!((come([put.clone(), finish.clone()]), come([finish, put])), (Some(true), Some(false)));
}

/// The pages say that an item went on only by bringing it. A store never gives up a copy for a word about another.
#[test]
fn a_page_never_ends_an_item_that_is_live_further_on() {
    let (mut old, mut new) = (L::new(), L::new());
    set(&mut old, live(at(0, 1, 0), Text("first", 1)));
    set(&mut new, live(at(0, 1, 2), Text("third", 1)));
    let ask = new_pass().ask(&old, &Limits::default()).unwrap();
    let (answer, changes) = new.answer(&ask, &honest(), &Limits::default()).unwrap();
    assert_eq!((answer.live.len(), answer.done.len(), changes.len()), (1, 0, 0));
    walk(&mut old, &mut new, [&honest(); 2], &Limits::default());
    assert_eq!(old.body(at(0, 1, 2)), Some(&Text("third", 1)));
}

/// The other store is opened again, empty, after it took the first page: the pass must not end as if it still had it.
#[test]
fn a_pass_ends_with_the_life_it_was_made_with() {
    let mut a = L::new();
    (0..10).for_each(|c| set(&mut a, live(at(0, c, 0), Text("item", 1))));
    let (first, second) = (IdSource::for_test(term(100)), IdSource::for_test(term(200)));
    let (before, after) = (Judge::new(NOW, &first), Judge::new(NOW, &second));
    let limits = Limits::new(5, 10_000);
    let (mut b, mut pass) = (L::new(), Pass::new(first.term(), a.newest(), &[]));
    let ask = pass.ask(&a, &limits).unwrap();
    let (answer, _) = b.answer(&ask, &before, &limits).unwrap();
    let mut step = pass.take(&a, &ask, answer.clone(), &honest(), &limits).unwrap();
    let message = step.send.remove(0);
    // opened again before it receives the page: the page is taken, and its acknowledgement says by whom
    let got = b.receive(message.clone(), &after).unwrap();
    assert_eq!((got.take.len(), got.ack), (5, Ack { of: second.term(), refused: 0 }));
    let again = pass.take(&a, &ask, answer, &honest(), &limits).unwrap();
    assert_eq!(pass.confirm(step.then, &[got.ack]), Err(PageError::OtherLife));
    assert_eq!(pass.confirm(again.then, &[]), Err(PageError::Range), "a message that nobody acknowledged");
    // opened again after it received the page
    let got = b.receive(message, &before).unwrap();
    got.take.into_iter().for_each(|c| set(&mut b, c));
    let ask = pass.ask(&a, &limits).unwrap();
    let (answer, _) = b.answer(&ask, &before, &limits).unwrap();
    let step = pass.take(&a, &ask, answer, &honest(), &limits).unwrap();
    pass.confirm(step.then, &[]).unwrap();
    b = L::new();
    let ask = pass.ask(&a, &limits).unwrap();
    assert_eq!(b.answer(&ask, &after, &limits).unwrap_err(), PageError::OtherLife);
    let (mut answer, _) = b.answer(&Ask { of: second.term(), ..ask.clone() }, &after, &limits).unwrap();
    assert_eq!(pass.take(&a, &ask, answer.clone(), &honest(), &limits).unwrap_err(), PageError::OtherLife);
    answer.of = first.term();
    assert_eq!(pass.take(&a, &Ask { of: second.term(), ..ask }, answer, &honest(), &limits).unwrap_err(), PageError::OtherLife);
    assert!(!pass.is_over());
    // the next one, with the store as it is now, gives it everything
    walk(&mut a, &mut b, [&honest(), &after], &limits);
    assert_eq!(b.live_len(), 10);
}

/// A step belongs to its pass: what an earlier one did, before the present one began, does not move it on.
#[test]
fn a_step_of_an_earlier_pass_does_not_confirm_a_new_one() {
    let (mut a, b) = (L::new(), L::new());
    set(&mut a, done(0, 0, 1, 0));
    let step = |pass: &Pass| {
        let ask = pass.ask(&a, &Limits::default()).unwrap();
        let (answer, _) = b.answer(&ask, &honest(), &Limits::default()).unwrap();
        pass.take(&a, &ask, answer, &honest(), &Limits::default()).unwrap().then
    };
    let (earlier, mut now) = (new_pass(), new_pass());
    assert_eq!(now.confirm(step(&earlier), &[]), Err(PageError::Range));
    now.confirm(step(&now), &[]).unwrap();
}

/// The other store takes in two items for each one that a page brings, all with new ids, which sort last. What it held when
/// the pass began is still compared in a bounded number of questions.
#[test]
fn a_pass_ends_though_the_other_store_grows_faster_than_it_walks() {
    let (mut a, mut b) = (L::new(), L::new());
    (0..40).for_each(|c| set(&mut b, live(at(0, c, 0), Text("item", 1))));
    let limits = Limits::new(4, 10_000);
    let (mut pass, mut asks, mut next) = (Pass::new(OWN.term(), a.newest().max(b.newest()), &[]), 0, 40);
    while let Some(ask) = pass.ask(&a, &limits) {
        asks += 1;
        assert!(asks <= 11, "question {asks} asks from {}", ask.from);
        let (answer, _) = b.answer(&ask, &honest(), &limits).unwrap();
        (0..8).for_each(|_| {
            set(&mut b, live(at(0, next, 0), Text("new", 1)));
            next += 1;
        });
        let step = pass.take(&a, &ask, answer, &honest(), &limits).unwrap();
        step.changes.into_iter().for_each(|c| set(&mut a, c));
        pass.confirm(step.then, &[]).unwrap();
    }
    assert!((0..40).all(|c| a.value(id(0, c)).is_some()));
}

/// The other store holds an item of a clock that is a day ahead, so its own new ids sort before the pass's end, and it takes
/// in more than a page brings. The pass ends all the same, and has compared what is behind that term.
#[test]
fn a_pass_does_not_wait_for_ids_that_a_store_has_yet_to_issue() {
    let (mut a, mut b) = (L::new(), L::new());
    let far = Term::for_test(NOW + 86_000_000, None, 9);
    let beyond = ItemRef { id: ItemId::new(far, 3).unwrap(), hop: 0 };
    set(&mut b, live(beyond, Text("of a fast clock", 1)));
    let mut own = IdSource::for_test(Term::for_test(NOW, None, 4));
    let mut put = |b: &mut L| {
        let at = ItemRef { id: own.issue().unwrap(), hop: 0 };
        set(b, live(at, Text("new", 1)));
        (at, own.upcoming().unwrap())
    };
    let first: Vec<ItemRef> = (0..10).map(|_| put(&mut b).0).collect();
    let next = put(&mut b).1;
    let limits = Limits::new(4, 10_000);
    let (mut pass, mut asks) = (Pass::new(OWN.term(), a.newest().max(b.newest()), &[next]), 0);
    while let Some(ask) = pass.ask(&a, &limits) {
        asks += 1;
        assert!(asks < 8, "question {asks} asks from {}", ask.from);
        let (answer, _) = b.answer(&ask, &honest(), &limits).unwrap();
        (0..8).for_each(|_| {
            put(&mut b);
        });
        let step = pass.take(&a, &ask, answer, &honest(), &limits).unwrap();
        step.changes.into_iter().for_each(|c| set(&mut a, c));
        pass.confirm(step.then, &[]).unwrap();
    }
    assert!(pass.is_over() && first.iter().chain([&beyond]).all(|at| a.value(at.id).is_some()));
}

#[test]
fn the_newest_id_is_the_last_of_the_last_run_or_item_and_the_one_after_it_may_be_of_the_next_term() {
    let mut l = L::new();
    assert_eq!(l.newest(), None);
    set(&mut l, done(0, 3, 10, 0));
    assert_eq!(l.newest(), Some(id(0, 12)));
    set(&mut l, live(at(0, 40, 0), Text("item", 1)));
    assert_eq!(l.newest(), Some(id(0, 40)));
    let last = id(0, LAST_COUNTER);
    assert_eq!(id(0, 40).following(), Some(id(0, 41)));
    let next = last.following().unwrap();
    assert!(next > last && next.counter() == 0 && next.to_u128() >> 32 == (last.to_u128() >> 32) + 1);
    assert_eq!(ItemId::from_u128(u128::MAX - 1).unwrap().following(), None);
    // an item with the very last id of a term is still inside the pass
    let (mut a, mut b) = (L::new(), L::new());
    set(&mut b, live(ItemRef { id: last, hop: 0 }, Text("last", 1)));
    walk(&mut a, &mut b, [&honest(), &honest()], &Limits::default());
    assert_eq!(a.live_len(), 1);
}

// ── what another node may send ──

fn ticket(at: ItemRef) -> Ticket {
    Ticket { at, print: Fingerprint([1; 16]) }
}
fn run(t: u64, counter: u32, len: u32, hop: u32) -> Run {
    Run::new(id(t, counter), len, hop).unwrap()
}

#[test]
fn a_question_that_is_backwards_out_of_order_overlapping_or_too_long_is_refused() {
    let mut b = L::new();
    set(&mut b, done(0, 0, 50, 0));
    let ask = |from, to, live: &[ItemRef], done: &[Run]| Ask { of: OWN.term(), from, to, limits: Limits::default(), live: live.iter().map(|at| ticket(*at)).collect(), done: done.to_vec() };
    let answer = |a: &Ask| b.answer(a, &honest(), &Limits::default()).map(drop);
    let (first, end) = (id(0, 2), Some(id(0, 20)));
    assert_eq!(answer(&ask(first, end, &[at(0, 2, 0), at(0, 10, 0), at(0, 19, 0)], &[run(0, 3, 7, 1), run(0, 11, 1, 0), run(0, 12, 7, 0)])), Ok(()), "an honest one");
    for (from, to) in [(id(0, 4), id(0, 2)), (id(0, 3), id(0, 3)), (id(1, 5), id(0, 0))] {
        assert_eq!(answer(&ask(from, Some(to), &[], &[])), Err(PageError::Range), "{from} to {to}");
    }
    let bad: &[(&[ItemRef], &[Run])] = &[
        (&[at(0, 5, 0), at(0, 4, 0)], &[]),
        (&[at(0, 5, 0), at(0, 5, 1)], &[]),
        (&[], &[run(0, 5, 2, 0), run(0, 3, 1, 0)]),
        (&[], &[run(0, 5, 3, 0), run(0, 7, 3, 0)]),
        (&[at(0, 7, 0)], &[run(0, 5, 3, 0)]),
        (&[at(0, 5, 0)], &[run(0, 5, 3, 0)]),
        (&[at(0, 1, 0)], &[]),
        (&[at(0, 20, 0)], &[]),
        (&[], &[run(0, 1, 2, 0)]),
        (&[], &[run(0, 19, 2, 0)]),
    ];
    for (live, done) in bad {
        assert_eq!(answer(&ask(first, end, live, done)), Err(PageError::Order), "{live:?} {done:?}");
    }
    let many = |n: u32| (0..n).map(|c| at(3, c, 0)).collect::<Vec<_>>();
    assert_eq!(answer(&ask(first, None, &many(PAGE_ENTRIES as u32 - 1), &[run(4, 0, 1, 0)])), Ok(()));
    assert_eq!(answer(&ask(first, None, &many(PAGE_ENTRIES as u32), &[run(4, 0, 1, 0)])), Err(PageError::Size));
}

/// Four hundred runs over one another made a page of 19 kB into 4,000,000 changes. Refused, and whatever is accepted costs
/// no more than a page of this store's own entries.
#[test]
fn the_work_of_one_question_is_bounded_by_a_page() {
    let mut b = L::new();
    (0..40_000).filter(|c| c % 2 == 0).for_each(|c| set(&mut b, done(0, c, 1, 5)));
    let ask = |done| Ask { of: OWN.term(), from: ItemId::FIRST, to: None, limits: Limits::new(usize::MAX, usize::MAX), live: vec![], done };
    assert_eq!(b.answer(&ask((0..400).map(|i| run(0, 0, 40_000 - i, 1)).collect()), &honest(), &Limits::new(usize::MAX, usize::MAX)).unwrap_err(), PageError::Order);
    let (answer, changes) = b.answer(&ask(vec![run(0, 0, 40_000, 1)]), &honest(), &Limits::new(usize::MAX, usize::MAX)).unwrap();
    assert_eq!((answer.done.len(), answer.to), (PAGE_ENTRIES, Some(id(0, 2 * PAGE_ENTRIES as u32))));
    assert_eq!(changes, [done(0, 0, 2 * PAGE_ENTRIES as u32, 1)], "a run that is taken whole is one change and one record, however many gaps it fills");
}

#[test]
fn an_answer_that_is_not_to_the_question_or_breaks_a_page_is_refused_whole() {
    let mut a = L::new();
    (0..6).for_each(|c| set(&mut a, live(at(0, c, 0), Text("item", 1))));
    let (limits, pass) = (Limits::new(3, 1_000), new_pass());
    let ask = pass.ask(&a, &limits).unwrap();
    assert_eq!(ask.to, Some(id(0, 3)));
    let good = Answer { of: OWN.term(), from: ask.from, to: Some(id(0, 2)), live: vec![(at(0, 0, 3), Text("up", 1))], done: vec![run(0, 1, 1, 7)], want: vec![at(0, 0, 0)], took: 0, refused: 0 };
    let take = |answer: Answer<Text>| pass.take(&a, &ask, answer, &honest(), &limits).map(|s| s.changes.len());
    assert_eq!(take(good.clone()), Ok(2));
    for to in [Some(ItemId::FIRST), Some(id(0, 4)), None] {
        assert_eq!(take(Answer { to, ..good.clone() }), Err(PageError::Range), "{to:?}");
    }
    assert_eq!(take(Answer { from: id(0, 1), ..good.clone() }), Err(PageError::Range), "the answer to another question");
    assert_eq!(take(Answer { live: vec![(at(0, 2, 3), Text("up", 1))], ..good.clone() }), Err(PageError::Order), "an item outside the answer's range");
    assert_eq!(take(Answer { done: vec![run(0, 1, 2, 7)], ..good.clone() }), Err(PageError::Order), "a run that leaves it");
    assert_eq!(take(Answer { done: vec![run(0, 0, 2, 7)], ..good.clone() }), Err(PageError::Order), "a run over an item");
    assert_eq!(take(Answer { want: vec![at(0, 2, 0)], ..good.clone() }), Err(PageError::Order), "a want outside it");
    assert_eq!(take(Answer { want: vec![at(0, 0, 0), at(0, 0, 0)], ..good.clone() }), Err(PageError::Order), "a want twice");
    let mut gone = L::new();
    set(&mut gone, live(at(0, 0, 0), Text("item", 1)));
    let small = pass.ask(&gone, &limits).unwrap();
    assert_eq!(pass.take(&a, &small, Answer { want: vec![at(0, 1, 0)], ..good }, &honest(), &limits).unwrap_err(), PageError::Order, "a want that was not asked about");
}

#[test]
fn a_message_of_changes_out_of_order_or_too_long_is_refused_whole() {
    let l = L::new();
    let item = |c| live(at(0, c, 0), Text("item", 1));
    assert_eq!(l.receive(vec![item(1), done(0, 2, 3, 0), item(5)], &honest()).unwrap().take.len(), 3);
    for bad in [vec![item(2), item(1)], vec![item(1), item(1)], vec![done(0, 2, 3, 0), item(4)], vec![done(0, 2, 3, 0), done(0, 4, 3, 0)]] {
        assert_eq!(l.receive(bad, &honest()), Err(PageError::Order));
    }
    assert_eq!(l.receive((0..=PAGE_ENTRIES as u32).map(item).collect(), &honest()), Err(PageError::Size));
}

/// Any question, answer and message, well formed or not: nothing panics, and an answer stays within its page.
#[test]
fn whatever_another_node_sends_nothing_panics_and_a_page_stays_bounded() {
    let mut r = Rng(5);
    let ends = [0, 1, 2, 3, 4, 5, LAST_COUNTER - 1, LAST_COUNTER];
    let (mut answered, mut taken) = (0, 0);
    for round in 0..40_000 {
        let mut ids: Vec<ItemId> = (0..24).map(|_| id(r.below(3), ends[r.below(8) as usize])).collect();
        if round % 2 == 0 {
            ids[12..].sort(); // half of them well formed more often
            ids[12] = ItemId::FIRST;
        }
        let mut l = L::new();
        for id in &ids[..8] {
            let hop = r.below(4) as u32;
            let len = if r.below(9) == 0 { u32::MAX - 9 } else { 1 + r.below(5) as u32 };
            if r.below(2) == 0 { set(&mut l, live(ItemRef { id: *id, hop }, Text("x", 1))) } else if let Some(run) = Run::new(*id, len, hop) { set(&mut l, Change::Done(run)) }
        }
        let (mut lives, mut runs) = (Vec::new(), Vec::new());
        for id in &ids[13..13 + r.below(5) as usize] {
            let hop = r.below(4) as u32;
            if r.below(2) == 0 { lives.push(ItemRef { id: *id, hop }) } else { runs.extend(Run::new(*id, if r.below(9) == 0 { u32::MAX - 9 } else { 1 + r.below(2) as u32 }, hop)) }
        }
        let own = IdSource::for_test(ids[0].term());
        let judge = Judge::new(NOW, if r.below(2) == 0 { &own } else { &OWN });
        let limits = Limits::new(r.below(4) as usize, r.below(300) as usize);
        let mut to = |k: usize| (r.below(4) > 0).then(|| ids[k]);
        let ask = Ask { of: OWN.term(), from: ids[12], to: to(20), limits, live: lives.iter().map(|at| ticket(*at)).collect(), done: runs.clone() };
        let mut changes = Vec::new();
        if let Ok((answer, take)) = l.answer(&ask, &judge, &limits) {
            answered += 1;
            assert!(answer.live.len() + answer.done.len() <= limits.entries.max(1) && answer.size() <= limits.bytes.max(3 * ENTRY_BYTES + 1));
            changes = take;
        }
        let bad = Answer { of: OWN.term(), from: ItemId::FIRST, to: to(20), live: lives.iter().map(|at| (*at, Text("y", 3))).collect(), done: runs.clone(), want: vec![], took: u32::MAX, refused: u32::MAX };
        let mine = new_pass().ask(&l, &Limits::default()).unwrap();
        if let Ok(step) = new_pass().take(&l, &mine, bad, &judge, &limits) {
            taken += 1;
            changes.extend(step.changes);
        }
        let message = lives.into_iter().map(|at| live(at, Text("z", 3))).chain(runs.into_iter().map(Change::Done)).collect();
        changes.extend(l.receive(message, &judge).map_or(vec![], |got| got.take));
        changes.into_iter().for_each(|c| set(&mut l, c));
        canonical(&l);
    }
    assert!(answered > 5_000 && taken > 5_000, "{answered} and {taken}: too few got past the checks to say anything");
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
    let newest = Term::for_test(NOW, None, 5);
    let back = Term::for_test(NOW - HOUR, Some(newest), 0);
    assert!(back > newest, "a clock an hour back: later work still sorts after earlier work");
    assert_eq!(Term::for_test(NOW + HOUR, Some(newest), 0).date_ms(), NOW + HOUR);
    // followed up to half of what others accept, and no further
    let ahead = |h: u64| Term::for_test(NOW + h * HOUR, None, 0);
    assert_eq!(Term::for_test(NOW, Some(ahead(11)), 0).date_ms(), NOW + 11 * HOUR + 1);
    assert_eq!(Term::for_test(NOW, Some(ahead(12)), 0).date_ms(), NOW);
    assert_eq!(Term::for_test(NOW, Some(ahead(13)), 0).date_ms(), NOW);
    // a forged term as far ahead as others accept: the next honest one is not dated past what they accept
    let forged = Term::for_test(NOW + FAR_AHEAD_MS, None, 0);
    assert_eq!(Term::for_test(NOW, Some(forged), 0).date_ms(), NOW);
    assert_eq!(Term::for_test(u64::MAX, None, u64::MAX).date_ms(), (1 << 48) - 1, "and it never leaves its bits");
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
            let mut ids = IdSource::open(node, newest);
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
    let mut ids = IdSource::for_test(term(0));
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
    let order = |lane: &mut Lane| std::iter::from_fn(|| lane.next(|_| Offer::Take)).map(|t| t.at.id.counter()).collect::<Vec<_>>();
    assert_eq!(order(&mut lane.clone()), [5, 1, 2, 9, 3]);
    let first = lane.next(|_| Offer::Take).unwrap();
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
    assert_eq!(l.apply(done(0, 1, 1, 0)).ended.len(), 1); // finished
    lane.arrive(l.apply(live(at(0, 2, 0), high)).ticket.unwrap()); // replaced
    assert_eq!(lane.tickets(), 6);
    let got: Vec<ItemRef> = std::iter::from_fn(|| lane.next(|t| if l.value(t.at.id) == Some(t.value()) { Offer::Take } else { Offer::Drop })).map(|t| t.at).collect();
    assert_eq!(got, [at(0, 3, 0), at(0, 0, 1), at(0, 2, 0)], "each live item once");
}

/// An item whose completion is being logged is not offered, and if the log then refuses it, it is, in its old place.
#[test]
fn a_ticket_that_is_kept_keeps_its_place() {
    let mut l = L::new();
    let mut lane = Lane::in_id_order((0..4).map(|c| l.apply(live(at(0, c, 0), Text("item", 1))).ticket.unwrap()));
    let busy = |t: &Ticket| match t.at.id.counter() {
        0 => Offer::Drop,
        1 => Offer::Keep,
        _ => Offer::Take,
    };
    assert_eq!(lane.next(busy).map(|t| t.at), Some(at(0, 2, 0)), "the ones behind it are served");
    assert_eq!(lane.next(|_| Offer::Keep), None);
    let rest: Vec<u32> = std::iter::from_fn(|| lane.next(|_| Offer::Take)).map(|t| t.at.id.counter()).collect();
    assert_eq!(rest, [1, 3]);
    // what is dropped behind a kept ticket is that one, not the front
    let mut lane = Lane::in_id_order((0..4).map(|c| l.live().nth(c).unwrap().0));
    let busy = |t: &Ticket| [Offer::Keep, Offer::Keep, Offer::Drop, Offer::Drop][t.at.id.counter() as usize];
    assert_eq!((lane.next(busy), lane.tickets()), (None, 2));
    assert_eq!(lane.next(|_| Offer::Take).map(|t| t.at), Some(at(0, 0, 0)));
}

// ── the store's leases ──

/// Without a driver a store is its owner's: it hands out, takes back and lets a lease run out.
#[test]
fn a_store_hands_an_item_to_one_at_a_time() {
    let (store, _) = Store::<super::log_tests::Text>::open("127.0.0.1:1", None).unwrap();
    let ticket = store.put(super::log_tests::Text("a".into())).unwrap().ticket.unwrap();
    assert_eq!(store.lease(&ticket, 60_000).unwrap(), Offer::Take);
    assert_eq!(store.lease(&ticket, 60_000).unwrap(), Offer::Drop, "somebody has it");
    assert!(store.waiting().is_empty() && store.leased() == 1 && store.next_lapse_ms().unwrap() > 50_000);
    assert_eq!(store.give_back(ticket.at), Some(ticket));
    assert_eq!(store.give_back(ticket.at), None, "once");
    assert_eq!(store.waiting().len(), 1);
    assert_eq!(store.lease(&ticket, 0).unwrap(), Offer::Take);
    assert_eq!((store.lapsed(), store.lapsed()), (vec![ticket], vec![]));
    // finished or advanced under a lease: the lease goes with it
    store.lease(&ticket, 60_000).unwrap();
    let next = store.advance(ticket.at, super::log_tests::Text("b".into())).unwrap().ticket.unwrap();
    assert_eq!(store.leased(), 0);
    assert_eq!(store.lease(&next, 60_000).unwrap(), Offer::Take);
    store.finish(next.at).unwrap();
    assert_eq!((store.leased(), store.lapsed()), (0, vec![]));
}

/// Of two leases of an item the longer one counts.
#[test]
fn a_lease_is_only_ever_made_longer() {
    let at = |c| ItemRef { id: ItemId::new(Term::for_test(5, None, 1), c).unwrap(), hop: 0 };
    let mut t = super::lease::LeaseTable::default();
    t.hold(at(1), 100);
    t.hold(at(1), 50);
    t.hold(at(2), 70);
    assert_eq!((t.next_end(), t.len()), (Some(70), 2));
    assert!(t.runs(at(1), 99) && !t.runs(at(1), 100));
    assert_eq!(t.ended(69), vec![]);
    assert_eq!(t.ended(100), vec![at(2), at(1)]);
    assert_eq!((t.next_end(), t.len()), (None, 0));
}
