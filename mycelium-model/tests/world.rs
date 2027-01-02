//! The role machine of `mycelium::item_ledger`, run against the model of its design: 20,000 random runs of each kind, or
//! `MYCELIUM_WORLD_RUNS`, from seed `MYCELIUM_WORLD_SEED`. CI runs them from seed 0, and then from a fresh one. A failure names its
//! seed: `MYCELIUM_WORLD_SEED` with that and `MYCELIUM_WORLD_RUNS=1` repeats it, and `MYCELIUM_WORLD_TAIL` prints more of the run.

use mycelium::item_ledger::role::Part::{self, Auto, Mirror, Primary};
use mycelium_model::world::{Setup, World};
use std::collections::BTreeMap;

fn setup(parts: &[Part], logs: &str, crashes: u8, page: usize) -> Setup {
    Setup { parts: parts.to_vec(), logs: logs.chars().collect(), items: 2, hops: 2, crashes, sick: true, hang: true, page, events: 400, stops: true }
}

fn runs() -> u64 {
    std::env::var("MYCELIUM_WORLD_RUNS").ok().and_then(|n| n.parse().ok()).unwrap_or(20_000)
}

/// With fewer runs than this, some kind of event may be in none of them.
const ENOUGH: u64 = 1_000;

fn one(name: &str, setup: Setup, seed: u64) -> World {
    let mut world = World::new(setup, seed.wrapping_mul(0x9E37_79B9).wrapping_add(1));
    if let Err(why) = world.run() {
        panic!("{name}, seed {seed}: {why}");
    }
    world
}

fn all(name: &str, make: impl Fn(u64) -> Setup) -> BTreeMap<String, u64> {
    let from = std::env::var("MYCELIUM_WORLD_SEED").ok().and_then(|n| n.parse().ok()).unwrap_or(0);
    let mut seen = BTreeMap::new();
    eprintln!("world {name}: {} runs from seed {from}", runs());
    for seed in from..from + runs() {
        let world = one(name, make(seed), seed);
        for (what, n) in world.seen {
            *seen.entry(what).or_insert(0) += n;
        }
    }
    eprintln!("world {name}: {seen:?}");
    if runs() < ENOUGH {
        eprintln!("world {name}: too few runs to say that each kind of event was among them");
        return seen;
    }
    for what in ["crash", "take", "work", "timeout", "sent compare", "sent values", "warned: rivals", "warned: gave way", "warned: fill limit"] {
        assert!(seen.contains_key(what), "{name}: no run had a {what}, so nothing was shown about it: {} runs from seed {from}", runs());
    }
    seen
}

/// What a crash leaves of each node's log: nothing, all, a part, or a damaged file, each as often as the others, and each beside
/// each.
fn logs(seed: u64, nodes: u32) -> String {
    (0..nodes).map(|i| ['n', 'w', 'p', 'd'][(seed / 4u64.pow(i)) as usize % 4]).collect()
}

fn random(parts: &[Part], seed: u64) -> Setup {
    let nodes = parts.len() as u32;
    setup(parts, &logs(seed, nodes), 1 + (seed / 64) as u8 % 5, 1 + (seed / 320) as usize % 3)
}

#[test]
fn two_auto_nodes() {
    all("two auto", |s| random(&[Auto, Auto], s));
}

#[test]
fn a_configured_primary_and_its_mirror() {
    all("configured", |s| random(&[Primary, Mirror], s));
}

#[test]
fn two_configured_primaries() {
    all("two configured", |s| random(&[Primary, Primary], s));
}

fn three(s: u64) -> Setup {
    random([&[Auto, Auto, Auto], &[Primary, Mirror, Mirror], &[Auto, Primary, Auto], &[Mirror, Auto, Primary], &[Primary, Primary, Auto]][s as usize % 5], s / 5)
}

#[test]
fn three_nodes() {
    all("three", three);
}

/// Runs that found something once, far from seed 0. Three nodes, the first four: a node opened beside a mirror that it had heard of a
/// moment before. The next two: the model had no step for a node that leaves the role to a candidate, as its log refuses. The
/// others: here a machine that takes "it has taken in all" for "it has given all" opens beside one that holds more.
#[test]
fn seeds_that_found_something() {
    for seed in [9_003_470, 20_011_025, 30_025_289, 40_006_290, 61_039_514, 83_006_038] {
        one("three", Setup { stops: false, ..three(seed) }, seed);
    }
    // One more draw of the dice, in the world or in a machine, and a seed is another run. So each says that it still gets there.
    let gets_there = |name: &str, setup: Setup, seed: u64| {
        let seen = one(name, setup, seed).seen;
        assert!(seen.contains_key("a mirror took all and holds more"), "{name}, seed {seed}: it shows nothing any more; find another");
    };
    gets_there("three", three(1_073_643), 1_073_643);
    gets_there("configured", random(&[Primary, Mirror], 94_484), 94_484);
    gets_there("two configured", random(&[Primary, Primary], 1_033_488), 1_033_488);
}

/// The same, with stores that may be stopped. The first three: a node was told to stop while it filled, and opened when the last answer came.
#[test]
fn seeds_that_found_something_about_a_stop() {
    one("two configured", random(&[Primary, Primary], 700_019_084), 700_019_084);
    one("configured", random(&[Primary, Mirror], 700_039_857), 700_039_857);
    one("three", three(700_033_500), 700_033_500);
    // one that filled heard that another serves, and then the last answer that it had waited for
    one("three", three(5_313_457_493_709_135), 5_313_457_493_709_135);
    // one that filled had two questions under way: the yes came first, and then that the pass was not over any more
    one("configured", random(&[Primary, Mirror], 1_028_605), 1_028_605);
}
