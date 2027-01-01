//! The facts over a store of this process alone: who gets which, and that the counts are right. That a store survives a crash, and that two become
//! one, is the ledger's to show (`src/item_ledger/`).

use crate::facts::{Content, Facts};
use crate::{BlackboardError, ClaimId, Claimed, ItemId, Miss, Predicate};
use bytes::Bytes;
use mycelium::item_ledger::driver::Companion as _;
use mycelium::item_ledger::{Body, LARGEST_BODY, Store, Stored};
use std::collections::{BTreeMap, BTreeSet};
use std::sync::Arc;
use std::time::Duration;

struct Board {
    facts: Facts,
    store: Store<Content>,
}

fn board_with(high_watermark: Option<u64>, lease: Duration) -> Arc<Board> {
    Arc::new(Board { facts: Facts::new("b".into(), high_watermark, lease), store: Store::open("n:1", None).unwrap().0 })
}

fn board() -> Arc<Board> {
    board_with(None, Duration::from_secs(60))
}

impl Board {
    fn post(&self, feeder: &str) -> ItemId {
        self.facts.post(&self.store, Content::new(surplus(feeder, "1.0"), Bytes::from(feeder.to_string()))).ok().unwrap()
    }
    fn claim(&self, p: &Predicate) -> Option<Claimed> {
        self.facts.claim(&self.store, p).ok().unwrap()
    }
    fn depth(&self) -> (u64, u64) {
        let d = Facts::depth(&self.store);
        (d.available, d.inflight)
    }
}

fn surplus(feeder: &str, kwh: &str) -> BTreeMap<String, String> {
    BTreeMap::from([("kind".to_string(), "surplus".to_string()), ("feeder".to_string(), feeder.to_string()), ("kwh".to_string(), kwh.to_string())])
}

fn feeder(n: &str) -> Predicate {
    Predicate::new().eq("feeder", n)
}

#[test]
fn predicate_equality_and_presence() {
    let f = surplus("4", "3.2");
    assert!(Predicate::new().eq("kind", "surplus").matches(&f));
    assert!(Predicate::new().eq("feeder", "4").present("kwh").matches(&f));
    assert!(!Predicate::new().eq("feeder", "9").matches(&f), "wrong value");
    assert!(!Predicate::new().present("price").matches(&f), "absent attr");
    assert!(Predicate::new().matches(&f), "empty predicate matches all");
}

/// ER29 (R11-02): constraints on one key are conjunctive, in either order. `eq(k, v)` then `present(k)` keeps
/// the equality (presence is implied by it); `present(k)` then `eq(k, v)` is the equality; two different
/// equalities on one key match nothing. Before the fix the later call replaced the earlier, so `eq("feeder",
/// "9").present("feeder")` matched feeder 4, and `eq("feeder","9").eq("feeder","4")` matched it too. The wire form
/// carries the same predicate (`rpc`'s encoder and decoder round-trip it).
#[test]
fn constraints_on_one_key_must_all_hold() {
    let f = surplus("4", "3.2");
    assert!(!Predicate::new().eq("feeder", "9").present("feeder").matches(&f), "a later presence must not drop the equality");
    assert!(!Predicate::new().present("feeder").eq("feeder", "9").matches(&f));
    assert!(Predicate::new().eq("feeder", "4").present("feeder").matches(&f));
    assert!(Predicate::new().present("feeder").eq("feeder", "4").matches(&f));
    assert!(!Predicate::new().eq("feeder", "9").eq("feeder", "4").matches(&f), "two equalities on one key: nothing matches");
    assert!(!Predicate::new().eq("feeder", "4").eq("feeder", "9").matches(&f));
    assert!(Predicate::new().eq("feeder", "4").eq("feeder", "4").matches(&f), "the same equality twice is one");
    assert_eq!(Predicate::new().eq("feeder", "9").eq("feeder", "4"), Predicate::new().eq("feeder", "4").eq("feeder", "9"),
        "two predicates that say the same thing compare equal, whatever the order of the calls");
    for p in [
        Predicate::new().eq("feeder", "9").present("feeder"),
        Predicate::new().eq("feeder", "9").eq("feeder", "4"),
        Predicate::new().eq("feeder", "4").present("kwh"),
    ] {
        assert_eq!(crate::rpc::predicate_round_trip(&p), Some(p.clone()), "the wire carries {p:?} whole");
    }
}

/// Everybody reads a fact, one claims it, and then nobody reads it either until it is given back.
#[test]
fn reading_is_shared_and_claiming_is_not() {
    let b = board();
    let (x, y) = (b.post("4"), b.post("9"));
    let read = |p: &Predicate| b.facts.read(&b.store, p).into_iter().map(|f| f.id).collect::<Vec<_>>();
    assert_eq!((read(&Predicate::new()), read(&feeder("9"))), (vec![x, y], vec![y]));
    let Claimed { claim, fact: got } = b.claim(&feeder("9")).unwrap();
    assert_eq!((got.id, got.attributes, &got.payload[..]), (y, surplus("9", "1.0"), &b"9"[..]));
    assert!(b.claim(&feeder("9")).is_none());
    assert_eq!((read(&Predicate::new()), b.depth()), (vec![x], (1, 1)));
    b.facts.release(&b.store, claim).ok().unwrap();
    assert_eq!((read(&Predicate::new()), b.depth()), (vec![x, y], (2, 0)));
    assert!(matches!(b.facts.release(&b.store, claim), Err(Miss::Error(BlackboardError::NotFound))), "nobody has it");
    assert!(b.claim(&feeder("1")).is_none());
}

/// The first posted of those that match, also after it was given back.
#[test]
fn a_claim_takes_the_first_posted() {
    let b = board();
    let posted: Vec<_> = ["4", "9", "4", "4"].map(|f| b.post(f)).into();
    let first = b.claim(&feeder("4")).unwrap();
    assert_eq!((first.fact.id, b.claim(&feeder("4")).unwrap().fact.id), (posted[0], posted[2]));
    b.facts.release(&b.store, first.claim).ok().unwrap();
    assert_eq!([b.claim(&feeder("4")).unwrap().fact.id, b.claim(&Predicate::new()).unwrap().fact.id], [posted[0], posted[1]]);
}

#[test]
fn an_ack_is_for_good_and_counts_once() {
    let b = board();
    b.post("4");
    let claim = b.claim(&Predicate::new()).unwrap().claim;
    b.facts.ack(&b.store, claim).ok().unwrap();
    for again in [b.facts.ack(&b.store, claim), b.facts.release(&b.store, claim)] {
        assert!(matches!(again, Err(Miss::Error(BlackboardError::NotFound))));
    }
    assert!(b.claim(&Predicate::new()).is_none());
    assert_eq!((b.depth(), b.facts.stats().acked), ((0, 0), 1));
}

/// Many that race for each of a few facts: each fact has one winner.
#[test]
fn claimers_that_race_never_get_the_same_fact() {
    let b = board();
    let posted: BTreeSet<_> = (0..200).map(|i| b.post(&(i % 5).to_string())).collect();
    let racers: Vec<_> = (0..8)
        .map(|n| {
            let b = Arc::clone(&b);
            std::thread::spawn(move || {
                let want = if n % 2 == 0 { Predicate::new() } else { feeder(&(n % 5).to_string()) };
                std::iter::from_fn(|| b.claim(&want).map(|c| c.fact.id)).collect::<Vec<_>>()
            })
        })
        .collect();
    let won: Vec<_> = racers.into_iter().flat_map(|r| r.join().unwrap()).collect();
    assert_eq!((won.len(), won.into_iter().collect::<BTreeSet<_>>()), (200, posted));
}

/// A claim that nobody acks in time: the fact can be claimed again, and it is counted. The first claimer may still ack it, once.
#[test]
fn a_claim_that_ends_gives_the_fact_back() {
    let b = board_with(None, Duration::from_millis(30));
    let id = b.post("4");
    let first = b.claim(&Predicate::new()).unwrap().claim;
    assert!(b.claim(&Predicate::new()).is_none());
    std::thread::sleep(Duration::from_millis(50));
    assert_eq!(b.depth(), (1, 0), "also before the tick that counts it");
    assert_eq!(b.facts.lapse(&b.store), [id]);
    assert!(b.facts.lapse(&b.store).is_empty());
    let second = b.claim(&Predicate::new()).unwrap().claim;
    assert!(second.fact == id && second != first);
    assert!(matches!(b.facts.release(&b.store, first), Err(Miss::Error(BlackboardError::NotFound))), "the second has it now");
    assert!(b.claim(&Predicate::new()).is_none());
    assert_eq!((b.facts.stats().claimed, b.facts.stats().requeued), (2, 1));
    std::thread::sleep(Duration::from_millis(50));
    b.facts.ack(&b.store, first).ok().unwrap(); // late, and nobody else did
    assert!(matches!(b.facts.ack(&b.store, second), Err(Miss::Error(BlackboardError::NotFound))), "both did the work, and the first ack counts");
    assert_eq!(b.depth(), (0, 0));
}

/// A bounded board refuses a post at its watermark and counts it; a claim makes room. What comes from another store is never refused.
#[test]
fn a_full_board_refuses_a_post_and_nothing_else() {
    use mycelium::item_ledger::Change;
    let (b, other) = (board_with(Some(2), Duration::from_secs(60)), board());
    b.post("1");
    b.post("2");
    let over = b.facts.post(&b.store, Content::new(surplus("3", "1.0"), Bytes::new()));
    assert!(matches!(over, Err(Miss::Error(BlackboardError::Backpressure { available: 2, high_watermark: 2 }))));
    let id = other.post("9");
    let at = mycelium::item_ledger::ItemRef { id, hop: 0 };
    b.store.carry(vec![Change::Live { at, body: other.store.body(at).unwrap() }]).unwrap();
    assert_eq!((b.depth(), b.facts.stats().rejected), ((3, 0), 1));
    b.claim(&feeder("1"));
    b.claim(&feeder("2"));
    b.post("4");
    assert_eq!((b.facts.stats().posted, b.facts.stats().rejected), (3, 1));
}

#[test]
fn a_fact_reads_back_as_it_was_and_nothing_else_reads() {
    for (attributes, payload) in [(surplus("4", "3.2"), "p"), (BTreeMap::new(), ""), (BTreeMap::from([(String::new(), "x".to_string())]), "y")] {
        let content = Content::new(attributes.clone(), Bytes::from(payload));
        let mut bytes = Vec::new();
        content.encode(&mut bytes).unwrap();
        assert_eq!(bytes.len(), content.size(), "the size is what it takes");
        let mut again = Vec::new();
        Content::decode(&bytes, content.fingerprint()).unwrap().encode(&mut again).unwrap();
        assert_eq!(again, bytes);
        for cut in 0..bytes.len() {
            assert!(Content::decode(&bytes[..cut], content.fingerprint()).is_none());
        }
        bytes.push(0);
        assert!(Content::decode(&bytes, content.fingerprint()).is_none());
    }
    // a name and its value, or the value and the payload, are told apart
    let print = |k: &str, v: &str, p: &str| Content::new(BTreeMap::from([(k.to_string(), v.to_string())]), Bytes::from(p.to_string())).fingerprint();
    assert!(print("ab", "", "") != print("a", "b", "") && print("a", "b", "") != print("a", "", "b"));
    let empty = Content::size_of(&surplus("4", "1"), 0);
    assert_eq!(Content::new(surplus("4", "1"), vec![0; LARGEST_BODY - empty].into()).size(), LARGEST_BODY);
}

/// The id that every reader knows acks nothing: it does not read as a claim.
#[test]
fn a_facts_id_is_no_claim() {
    let b = board();
    let id = b.post("4");
    let claim = b.claim(&Predicate::new()).unwrap().claim;
    assert_eq!((claim.fact, claim.to_string().parse()), (id, Ok(claim)));
    for text in [id.to_string(), format!("{id}.0"), format!("{id}."), format!("{id}.01"), format!("{claim}.1")] {
        assert!(text.parse::<ClaimId>().is_err(), "{text}");
    }
}

/// The same fact at two nodes, or in two lives of one: a claim that one gave is not one of the other's, and its late release frees nothing there.
#[test]
fn a_claim_of_another_life_frees_nothing() {
    let (a, b) = (board(), board());
    let at = mycelium::item_ledger::ItemRef { id: a.post("4"), hop: 0 };
    b.store.carry(vec![mycelium::item_ledger::Change::Live { at, body: a.store.body(at).unwrap() }]).unwrap();
    let (old, now) = (a.claim(&Predicate::new()).unwrap().claim, b.claim(&Predicate::new()).unwrap().claim);
    assert!(old.fact == now.fact && old != now);
    assert!(matches!(b.facts.release(&b.store, old), Err(Miss::Error(BlackboardError::NotFound))));
    assert!(b.claim(&Predicate::new()).is_none(), "it still has it");
    b.facts.release(&b.store, now).ok().unwrap();
}

/// Of a fact that was posted here and that nobody has claimed, a claim can only be made up. Of one from elsewhere this node cannot say that.
#[test]
fn an_ack_of_what_nobody_claimed_is_refused() {
    let (b, other) = (board_with(None, Duration::from_millis(30)), board());
    let made_up = |fact: ItemId| ClaimId { fact, number: 1 };
    let refused = |at: ItemId| matches!(b.facts.ack(&b.store, made_up(at)), Err(Miss::Error(BlackboardError::NotFound)));
    let (here, lapsed) = (b.post("1"), b.post("2"));
    assert!(refused(here) && refused(lapsed));
    assert_eq!(b.depth(), (2, 0));
    let late = b.claim(&feeder("2")).unwrap().claim;
    std::thread::sleep(Duration::from_millis(50));
    b.facts.lapse(&b.store);
    b.facts.ack(&b.store, late).ok().unwrap();
    let at = mycelium::item_ledger::ItemRef { id: other.post("3"), hop: 0 };
    b.store.carry(vec![mycelium::item_ledger::Change::Live { at, body: other.store.body(at).unwrap() }]).unwrap();
    b.facts.ack(&b.store, made_up(at.id)).ok().unwrap();
    // posted here and given out by another store that served too: its lease came here, and has run out
    let elsewhere = b.post("4");
    let ticket = b.store.waiting().into_iter().map(|w| w.0).find(|t| t.at.id == elsewhere).unwrap();
    b.store.lease(&ticket, 30).unwrap();
    std::thread::sleep(Duration::from_millis(50));
    b.facts.lapse(&b.store);
    b.facts.ack(&b.store, made_up(elsewhere)).ok().unwrap();
    // the role has moved, and may have moved back: another may have given it out
    b.facts.doors(&b.store, &mycelium::item_ledger::role::Doors::Open);
    b.facts.ack(&b.store, made_up(here)).ok().unwrap();
}
