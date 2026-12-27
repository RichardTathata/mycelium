//! The role machine of `mycelium::item_ledger`, run against the model of its design: 20,000 random runs of each kind, or
//! `MYCELIUM_WORLD_RUNS`, from seed `MYCELIUM_WORLD_SEED`. A failure names its seed; `MYCELIUM_WORLD_TAIL` prints more of the run.

use mycelium::item_ledger::role::Part::{self, Auto, Mirror, Primary};
use mycelium_model::world::{Setup, World};
use std::collections::BTreeMap;

fn setup(parts: &[Part], logs: &str, crashes: u8, page: usize) -> Setup {
    Setup { parts: parts.to_vec(), logs: logs.chars().collect(), items: 2, hops: 2, crashes, sick: true, hang: true, page, events: 400 }
}

fn runs() -> u64 {
    std::env::var("MYCELIUM_WORLD_RUNS").ok().and_then(|n| n.parse().ok()).unwrap_or(20_000)
}

fn all(name: &str, make: impl Fn(u64) -> Setup) -> BTreeMap<String, u64> {
    let from = std::env::var("MYCELIUM_WORLD_SEED").ok().and_then(|n| n.parse().ok()).unwrap_or(0);
    let mut seen = BTreeMap::new();
    for seed in from..from + runs() {
        let mut world = World::new(make(seed), seed.wrapping_mul(0x9E37_79B9) + 1);
        if let Err(why) = world.run() {
            panic!("{name}, seed {seed}: {why}");
        }
        for (what, n) in world.seen {
            *seen.entry(what).or_insert(0) += n;
        }
    }
    eprintln!("world {name}: {seen:?}");
    for what in ["crash", "take", "work", "timeout", "sent compare", "sent values", "warned: rivals", "warned: gave way", "warned: fill limit"] {
        assert!(seen.contains_key(what), "{name}: no run had a {what}, so nothing was shown about it");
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

#[test]
fn three_nodes() {
    all("three", |s| random([&[Auto, Auto, Auto], &[Primary, Mirror, Mirror], &[Auto, Primary, Auto], &[Mirror, Auto, Primary], &[Primary, Primary, Auto]][s as usize % 5], s / 5));
}
