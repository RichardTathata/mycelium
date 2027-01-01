//! What crosses comes back the same, and nothing else is a message.

use super::log_tests::Text;
use super::role::{Claim, advert, Knows, Refusal, Reply, Request, Stand};
use super::*;
use crate::NodeId;

fn node(port: u16) -> NodeId {
    NodeId::new("127.0.0.1", port).unwrap()
}
fn term(n: u64) -> Term {
    Term::for_test(1_800_000_000_000 + n, None, n)
}
fn at(c: u32, hop: u32) -> ItemRef {
    ItemRef { id: ItemId::new(term(1), c).unwrap(), hop }
}
fn full() -> Claim {
    Claim {
        stand: Stand::Mirror,
        term: Some(term(1)),
        configured: true,
        logged: true,
        accepts: false,
        empty: false,
        held: 7,
        newest: Some(at(9, 0).id),
        digest: 1 << 127 | 5,
        follows: Some(node(7)),
        ended: Some(term(2)),
        upcoming: Some(at(10, 0).id),
        whole: true,
        knows: vec![Knows { node: node(7), term: Some(term(2)), before: true }, Knows { node: "[::1]:9".parse().unwrap(), term: None, before: false }],
    }
}
fn claims() -> Vec<Claim> {
    let stands = [Stand::Opening, Stand::Candidate, Stand::Filling, Stand::Serving, Stand::Mirror];
    let mut all: Vec<Claim> = stands.into_iter().map(|stand| Claim { stand, ..full() }).collect();
    all.push(Claim::opening(true));
    all
}

fn requests() -> Vec<Request<Text>> {
    let mut ask = Ask::new(term(1), ItemId::FIRST, Some(at(50, 0).id), Limits::new(9, 1000));
    ask.live.push(Ticket { at: at(3, 1), print: Fingerprint([3; 16]) });
    ask.done.push(Run::new(at(4, 0).id, 6, 2).unwrap());
    let changes = vec![Change::Live { at: at(1, 4), body: Text("seed potatoes".into()) }, Change::Done(Run::one(at(2, 0)))];
    let mut all: Vec<_> = claims().into_iter().map(|claim| Request::State { claim, list: true }).collect();
    all.push(Request::Compare { ask, leases: vec![(at(3, 1), 5_000)] });
    all.push(Request::Values { to: term(1), of: term(2), changes, leases: vec![(at(1, 4), 1)] });
    all.extend([true, false].map(|you| Request::Leaves { of: term(7), you }));
    all
}

fn replies() -> Vec<Reply<Text>> {
    let mut answer = Answer::new(term(1), ItemId::FIRST, None);
    answer.live.push((at(1, 0), Text("bread".into())));
    answer.done.push(Run::one(at(2, 3)));
    answer.want.push(at(5, 0));
    (answer.took, answer.refused) = (1, 2);
    let mut all = vec![Reply::State { claim: full(), list: Some(1 << 40) }, Reply::State { claim: full(), list: None }, Reply::Compare(answer), Reply::Values(Ack { of: term(3), refused: 4 })];
    let page = [PageError::Range, PageError::Order, PageError::Size, PageError::OtherLife].map(Refusal::Page);
    let no = [Refusal::NotMine(Stand::Filling), Refusal::OtherLife, Refusal::NotYet, Refusal::Log, Refusal::NotAllowed];
    all.extend(page.into_iter().chain(no).map(Reply::No));
    all
}

/// Every message, by its text, since the types compare by nothing else.
#[test]
fn a_message_comes_back_the_same_and_only_whole() {
    let read = |b: &[u8]| wire::read_request::<Text>(b).map(|r| format!("{r:?}"));
    let answer = |b: &[u8]| wire::read_reply::<Text>(b).map(|r| format!("{r:?}"));
    let asked = requests().into_iter().map(|r| (wire::request(&r).unwrap(), format!("{r:?}"), Some(r.size()), true));
    let said = replies().into_iter().map(|r| (wire::reply(&r).unwrap(), format!("{r:?}"), if let Reply::Compare(a) = &r { Some(a.size()) } else { None }, false));
    for (bytes, text, size, asks) in asked.chain(said) {
        let read = |b: &[u8]| if asks { read(b) } else { answer(b) };
        assert_eq!(read(&bytes), Some(text.clone()));
        assert!(size.is_none_or(|s| bytes.len() <= s + wire::HEAD), "{} bytes: {text}", bytes.len());
        for cut in 0..bytes.len() {
            assert_eq!(read(&bytes[..cut]), None, "cut at {cut}: {text}");
        }
        let mut more = bytes.clone();
        more.push(0);
        assert_eq!(read(&more), None, "one byte too many: {text}");
        more.pop();
        more[0] += 1;
        assert_eq!(read(&more), None, "another format: {text}");
        // whatever a byte is changed to: a message or none, and no panic
        for i in 0..bytes.len() {
            for flip in [1, 0x80, 0xff] {
                let mut other = bytes.clone();
                other[i] ^= flip;
                let _ = read(&other);
            }
        }
    }
}

/// A flag is 0 or 1, and nothing else is read as one of them.
#[test]
fn a_flag_is_nothing_but_no_or_yes() {
    let mut bytes = wire::request(&Request::<Text>::State { claim: full(), list: true }).unwrap();
    for last in 2..=255 {
        *bytes.last_mut().unwrap() = last;
        assert!(wire::read_request::<Text>(&bytes).is_none(), "{last}");
    }
}

/// Each life of a store has a name, no other store's name is taken for one, and an entry under a name that is not its own is
/// not read.
#[test]
fn a_name_belongs_to_one_store_and_one_life() {
    let (one, other) = (advert::name_of("orders", Some(term(1))), advert::name_of("orders", Some(term(2))));
    assert!(one != other && one.ends_with(advert::SUFFIX) && advert::is_of("orders", &one) && advert::is_of("orders", &advert::name_of("orders", None)));
    for name in ["orders.store", "orders.x.store", "orders..store", "orders.opening", "ordersopening.store", &advert::name_of("orders.b", None), &advert::name_of("b.orders", None)] {
        assert!(!advert::is_of("orders", name), "{name}");
    }
    let mut cap = full().to_capability("shop", "orders");
    assert_eq!(Claim::from_capability("returns", &cap), None);
    cap.name = other.into();
    assert_eq!(Claim::from_capability("orders", &cap), None, "another life's");
}

/// A count is believed only as far as the bytes behind it go, so a small message cannot ask for much memory.
#[test]
fn a_count_that_lies_is_no_message() {
    let request = Request::<Text>::Values { to: term(1), of: term(2), changes: vec![], leases: vec![] };
    let mut bytes = wire::request(&request).unwrap();
    let last = bytes.len() - 4;
    for count in [1, 1_000, u32::MAX] {
        bytes[last..].copy_from_slice(&count.to_le_bytes());
        assert!(wire::read_request::<Text>(&bytes).is_none());
    }
}

#[test]
fn an_advertisement_comes_back_the_same_and_only_whole() {
    use crate::capability::CapValue;
    for claim in claims() {
        let cap = claim.to_capability("shop", "orders");
        assert_eq!((&*cap.namespace, &*cap.name), ("shop", advert::name_of("orders", claim.term).as_str()));
        assert_eq!(Claim::from_capability("orders", &cap).as_ref(), Some(&claim));
        assert!(cap.encode().len() < 1024, "{}", cap.encode().len());
        for name in cap.attributes.keys() {
            let mut other = cap.clone();
            other.attributes.insert(std::sync::Arc::clone(name), CapValue::Float(0.5));
            assert_eq!(Claim::from_capability("orders", &other), None, "{name}");
        }
        for name in ["state", "configured", "logged", "accepts", "empty", "whole", "held", "digest"] {
            let mut other = cap.clone();
            other.attributes.remove(name);
            assert_eq!(Claim::from_capability("orders", &other), None, "without {name}");
        }
    }
    let wrong = [("state", "leading"), ("term", "7"), ("digest", "+0000000000000000000000000000001"), ("follows", "nobody"), ("knows", "127.0.0.1:7 -"), ("knows", "127.0.0.1:7 - never")];
    for (name, value) in wrong {
        let cap = full().to_capability("shop", "orders").with(name, CapValue::Text(value.into()));
        assert_eq!(Claim::from_capability("orders", &cap), None, "{name} {value}");
    }
}
