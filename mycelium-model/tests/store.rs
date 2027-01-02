//! `mycelium_model::store`, run: a few configurations explored in full with their state counts pinned, the protocol seen to
//! come to rest, and each rule taken out seen to break a property. The whole list is `store-scope.txt`.

use mycelium_model::store::{FAULTS, StoreModel, build, comes_to_rest};
use stateright::{Checker, HasDiscoveries, Model};

fn model(configuration: &str) -> StoreModel {
    build(&configuration.split(' ').map(String::from).collect::<Vec<_>>())
}

/// The properties that break, if any, and the number of states.
fn explore(configuration: &str) -> (Vec<&'static str>, usize) {
    let run = model(configuration).checker().threads(4).spawn_bfs().join();
    let broken = run.discoveries().into_keys().filter(|name| !name.starts_with("rest")).collect();
    (broken, run.unique_state_count())
}

const PINNED: &[(&str, usize)] = &[
    ("one hops=3", 61_432),
    ("pair crash=2", 517_496),
    ("cpair crash=2 log=ww", 75_441),
    ("cpair crash=2 log=dw", 1_673_422),
    ("csecond crash=1", 224_378),
    ("cold crash=2 hang=1 takes=0 two=0", 218_532),
    ("pair crash=1 sick=1 log=ww", 2_847_136),
    ("pair crash=1 log=ww sick=1 forgood=1 takes=0 two=0", 870_796),
    ("cpair crash=1 late=0 calm=1", 81_618),
    ("cpair crash=1 stale=1 takes=0 two=0", 503_510),
    ("unheard puts=1 hops=1 takes=0 two=0 log=www blind=0 late=0 walk=0", 220_437),
    ("cpair2 crash=1 takes=0 two=0 blind=0 late=0 walk=0 calm=1", 6_475_891),
    ("pair crash=1 log=dd takes=0 two=0", 112_036),
    ("cpair crash=2 log=dw takes=0 two=0", 271_403),
    ("strangers log=ww lands=1 takes=0 two=0", 2_836_440),
    ("cpair crash=1 log=pw late=0 calm=1", 92_706),
    ("strangers takes=0 two=0 ahead=1", 58_217),
    ("strangers takes=0 two=0 ahead=2", 332_941),
    ("csecond crash=1 ahead=1", 122_228),
    ("three takes=0 two=0 blind=0 late=0 walk=0 ahead=1", 55_553),
];

#[test]
fn every_property_holds_in_every_state() {
    for (configuration, states) in PINNED {
        let (broken, seen) = explore(configuration);
        eprintln!("model store {configuration}: {seen} distinct states");
        assert_eq!(broken, [""; 0], "{configuration}");
        assert_eq!(seen, *states, "{configuration}: the bound moved — pin the new count here");
    }
}

/// Left alone, the protocol's own steps end, in whatever order they are taken.
#[test]
fn it_comes_to_rest() {
    for configuration in ["one hops=3", "pair crash=2 hang=1", "pair crash=1 log=ww sick=1 forgood=1 takes=0 two=0", "csecond crash=2 log=ww", "csecond crash=1 ahead=1"] {
        let (states, in_cycles) = comes_to_rest(&model(configuration));
        eprintln!("model store {configuration}: {states} states");
        assert_eq!(in_cycles, 0, "{configuration}");
    }
}

/// Each rule taken out, where that breaks something. What breaks nothing is listed with why it is kept.
#[test]
fn planted_every_rule_is_needed() {
    let cases = [
        ("donetop", "one"),
        ("hopup", "one"),
        ("hopdown", "one"),
        ("lww", "one"),
        ("keepown", "one"),
        ("nopush", "one"),
        ("nopull", "one"),
        ("absence", "pair crash=1 takes=0 two=0"),
        ("superseded", "one"),
        ("okrefused", "pair crash=1 sick=1 log=ww"),
        ("leasenewonly", "one"),
        ("nolease", "one"),
        ("norank", "one"),
        ("confstays", "cpair crash=1 late=0 calm=1"),
        ("nofill", "cpair crash=1 late=0 calm=1"),
        ("electempty", "cpair crash=1 late=0 calm=1"),
        ("endedold", "pair crash=1 takes=0 two=0"),
        ("passedold", "pair crash=1"),
        ("stopfirst", "one"),
        ("sentasasked", "one"),
        ("hurtserves", "pair crash=1 log=dd takes=0 two=0"),
        ("openingunseen", "cpair crash=2 log=nw late=0 calm=1"),
        ("resume", "unheard puts=1 hops=1 takes=0 two=0 log=www blind=0"),
        ("silent", "pair crash=1 takes=0 two=0"),
        ("nogiveway", "one"),
        ("oldlife", "pair crash=1 takes=0 two=0"),
        ("sickstays", "pair crash=1 log=ww sick=1 forgood=1 takes=0 two=0"),
        ("anymirror", "pair crash=1 log=dd takes=0 two=0"),
        ("wholewaits", "cpair crash=2 log=dw takes=0 two=0"),
        ("landkeeps", "pair crash=1 log=ww lands=1 takes=0 two=0"),
        ("nolimit", "cpair crash=1 late=0 hang=1"),
        ("oldlog", "cpair crash=1 log=pw late=0 calm=1"),
        ("aheadstays", "strangers takes=0 two=0 ahead=1"),
    ];
    // An ack for an item never seen is refused so that a mistyped id is not answered ok. An empty node ranks last, and a
    // configured one listens first, so that the role does not move without need: the copy comes first in any case. That a
    // mirror should join neither of two primaries was considered and is not needed.
    let harmless = ["ackany", "yieldempty", "hold", "confdeaf"];
    for (name, _) in FAULTS {
        let case = cases.iter().find(|c| c.0 == name);
        assert!(case.is_some() || harmless.contains(&name), "{name} has no case");
        if let Some((_, configuration)) = case {
            let configuration = format!("{configuration} mut={name}");
            // stops at the first property that breaks
            let run = model(&configuration).checker().threads(4).finish_when(HasDiscoveries::AnyFailures).spawn_bfs().join();
            let broken: Vec<_> = run.discoveries().into_keys().filter(|name| !name.starts_with("rest")).collect();
            let turns = broken.is_empty() && comes_to_rest(&model(&configuration)).1 > 0;
            eprintln!("planted {name}: {}", if turns { "it does not come to rest".into() } else { format!("{broken:?}") });
            assert!(!broken.is_empty() || turns, "{configuration} breaks nothing");
        }
    }
}
