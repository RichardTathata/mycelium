//! `store <configuration>` explores one configuration of [`mycelium_model::store`], written as in `store-scope.txt`. With
//! `LIVE=1` it checks instead that the protocol, left alone, comes to rest. `TRACE=1` prints how a property breaks, `SECS`
//! bounds the search. `store names` lists the rules that `mut=` takes out. `store-scope.sh` runs the whole list.

use mycelium_model::store::{COV, COVER, FAULTS, build, comes_to_rest};
use stateright::{Checker, Model};
use std::sync::atomic::Ordering::Relaxed;
use std::time::{Duration, Instant};

fn main() {
    let args: Vec<String> = std::env::args().skip(1).collect();
    if args.is_empty() || args[0] == "names" {
        return FAULTS.iter().for_each(|f| println!("{}", f.0));
    }
    let on = |name: &str| std::env::var(name).is_ok_and(|v| v == "1");
    let limit = Duration::from_secs(std::env::var("SECS").ok().and_then(|s| s.parse().ok()).unwrap_or(60));
    let (model, begun, name) = (build(&args), Instant::now(), args.join(" "));
    if on("LIVE") {
        let (states, in_cycles) = comes_to_rest(&model);
        let verdict = if in_cycles == 0 { "COMPLETE" } else { "BROKEN" };
        return println!("{verdict:<8} LIVE {name} | states {states}, in or behind a cycle of the protocol's own steps {in_cycles}, {:.1}s", begun.elapsed().as_secs_f32());
    }
    let run = model.checker().threads(4).timeout(limit).spawn_bfs().join();
    let found = run.discoveries();
    let broken: Vec<_> = found.iter().filter(|(name, _)| !name.starts_with("rest")).collect();
    let verdict = if !broken.is_empty() {
        "BROKEN"
    } else if run.is_done() && begun.elapsed() < limit {
        "COMPLETE"
    } else {
        "PARTIAL"
    };
    let rest = if found.contains_key("rest") { "" } else { " (no rest reached)" };
    println!("{verdict:<8} {name} | states {}, {:.1}s{rest}", run.unique_state_count(), begun.elapsed().as_secs_f32());
    for (property, path) in broken {
        println!("   {property}: {} steps", path.clone().into_actions().len());
        if on("TRACE") {
            println!("      {:?}\n      {:?}", path.clone().into_actions(), path.last_state());
        }
    }
    if on("COVER") {
        COVER.iter().zip(&COV).for_each(|(what, times)| println!("   {:>12} {what}", times.load(Relaxed)));
    }
}
