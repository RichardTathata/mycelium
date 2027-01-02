//! The `replay` class of `mycelium test --faults` (adopter-surface X6), which exists only under `sim`: a fleet
//! built from a declaration, recorded under the kernel, replayed with the clock paused, and compared decision for
//! decision. Its own binary because `sim` turns the seams on for the whole crate. Beside it, the shutdown's two recorded
//! fences (#913, #1107): pinned on the class's fresh recording, and on nodes stopped in several states.
#![cfg(feature = "sim")]

use mycelium::faults::{run, Class, ClassState, Options};
use mycelium::wire_check::{CheckOptions, Unit};

#[test]
fn the_replay_class_replays_the_fleet_decision_for_decision() {
    let units = vec![Unit {
        name: "p".into(),
        config: mycelium::NodeCapabilityConfig::from_toml_str("principal = \"p\"\n[[capability]]\nns = \"demo\"\nname = \"thing\"\nttl_secs = 5\n").unwrap(),
    }];
    let mut opts = Options::default();
    opts.classes = vec![Class::Replay];
    opts.seed = 11;
    let report = run(&units, &[], &CheckOptions::default(), &opts).expect("the run");
    let c = &report.classes[0];
    assert_eq!(c.state, ClassState::Passed, "{}", report.render());
    assert_eq!(c.checks.len(), 2, "two checks for the one unit: {}", report.render());
    assert!(c.checks.iter().all(|k| k.ok == Some(true)), "{}", report.render());
    assert_eq!(report.exit_code(), 0);
}

/// The tally heartbeat's stream after its grace (`src/agent/fleet_history.rs`).
const TICK: &str = "ae/tally-heartbeat";

/// **One node's recorded shutdown** holds its two fences once each, in order: the first before every send of the sweep, with no wait
/// between, and the second after the flush. After it no loop takes a wait: what is recorded there is the end of a pass under way,
/// which draws no `tick`.
fn assert_the_fences_frame_the_shutdown(trace: &mycelium_sim::Trace, node: &str) {
    use mycelium::sim_seam::{FENCE_BEGIN, FENCE_STOP};
    use mycelium_sim::trace::ChoiceKind;
    let own: Vec<_> = trace.entries().iter().filter(|c| c.node.as_deref() == Some(node)).collect();
    let text = || own.iter().map(|c| c.to_line()).collect::<Vec<_>>().join("\n");
    let at = |of: &str| {
        let all: Vec<usize> = own.iter().enumerate().filter(|(_, c)| c.stream == of).map(|(i, _)| i).collect();
        assert_eq!(all.len(), 1, "{node}: one `{of}`:\n{}", text());
        all[0]
    };
    let (begin, stop) = (at(FENCE_BEGIN), at(FENCE_STOP));
    let send = own[begin..].iter().position(|c| c.kind == ChoiceKind::Chan).map(|i| begin + i).unwrap_or_else(|| panic!("{node}: the sweep sends:\n{}", text()));
    assert!(own[begin + 1..send].iter().all(|c| c.kind != ChoiceKind::Timer), "{node}: a wait between the first fence and the sweep:\n{}", text());
    assert!(send < stop, "{node}: the sweep comes before the stop:\n{}", text());
    assert!(own.iter().filter(|c| c.stream == "shutdown-flush").all(|c| (own[begin].seq..own[stop].seq).contains(&c.seq)), "{node}: the flush is between the fences:\n{}", text());
    assert!(own[stop + 1..].iter().all(|c| !c.request.starts_with("tick(")), "{node}: a loop ticked after the stop:\n{}", text());
}

/// Removes a kept run's directory however the test ends, a failed assertion included.
struct RemoveOnDrop(std::path::PathBuf);

impl Drop for RemoveOnDrop {
    fn drop(&mut self) {
        let _ = std::fs::remove_dir_all(&self.0);
    }
}

/// Two units, so the class starts two nodes, each recorded and replayed alone.
fn two_units() -> Vec<Unit> {
    ["p", "q"].iter().map(|name| Unit {
        name: (*name).into(),
        config: mycelium::NodeCapabilityConfig::from_toml_str(&format!("principal = \"{name}\"\n[[capability]]\nns = \"demo\"\nname = \"thing\"\nttl_secs = 5\n")).unwrap(),
    }).collect()
}

/// **The replay class's recording, pinned for its shape** (#913's review, M3), on a fresh recording each run: every
/// started node (two units, so two) records its shutdown's two fences, each once and in its place. The class writes each recording's trace into its directory, which `keep` leaves in place; the test
/// removes it however it ends.
#[test]
fn the_replay_class_records_each_nodes_fences_once_and_in_their_places() {
    let units = two_units();
    let mut opts = Options::default();
    opts.classes = vec![Class::Replay];
    opts.seed = 11;
    opts.keep = true;
    let report = run(&units, &[], &CheckOptions::default(), &opts).expect("the run");
    let kept = report.kept.clone().expect("keep names the run's directory");
    let _cleanup = RemoveOnDrop(kept.clone());
    let started = report.classes[0].checks.iter().filter(|k| k.name.contains("is recorded under the kernel") && k.ok == Some(true)).count();
    assert_eq!(started, units.len(), "every unit's node was recorded: {}", report.render());
    for i in 0..units.len() {
        let path = kept.join("replay").join(format!("node-{i}.choices.trace"));
        let text = std::fs::read_to_string(&path).unwrap_or_else(|e| panic!("{}: {e}", path.display()));
        let trace = mycelium_sim::Trace::parse(&text).expect("the recorded trace parses");
        assert_the_fences_frame_the_shutdown(&trace, &format!("node-{i}"));
    }
}

/// Disarms this thread's shutdown plant however the test ends.
struct Disarm;

impl Drop for Disarm {
    fn drop(&mut self) {
        mycelium::test_util::hold_before_shutdown(None);
    }
}

/// **A loaded runner at shutdown replays** (#913's review, round 2: the fix's core, committed as a test). The
/// recording's thread is held 150 ms at the top of shutdown and then given one unrecorded 5 ms wait
/// (`test_util::hold_before_shutdown`): the recording's loops take their overdue waits in it, and the replay's would reach them
/// only after the sweep's strict reads. A replay's shutdown waits at its first fence until they have.
#[test]
fn a_loaded_runner_at_shutdown_replays_because_the_replay_waits_at_the_fence() {
    let _disarm = Disarm;
    mycelium::test_util::hold_before_shutdown(Some((150, 5)));
    let units = vec![Unit {
        name: "p".into(),
        config: mycelium::NodeCapabilityConfig::from_toml_str("principal = \"p\"\n[[capability]]\nns = \"demo\"\nname = \"thing\"\nttl_secs = 5\n").unwrap(),
    }];
    let mut opts = Options::default();
    opts.classes = vec![Class::Replay];
    opts.seed = 11;
    let report = run(&units, &[], &CheckOptions::default(), &opts).expect("the run");
    assert_eq!(report.classes[0].state, ClassState::Passed, "{}", report.render());
}

/// The waits of these nodes that are longer than their run.
const NEVER_COMPLETED: [&str; 0] = [];

/// One node recorded (or replayed) for `settle_ms`, then shut down `shutdowns` times at once. Past 5,000 ms the
/// heartbeat's grace (no peer) has ended and its ticker runs. Every wait goes through the timer seam,
/// so the replay takes them on the paused clock.
async fn one_node(kernel: mycelium_sim::Kernel, port: u16, replaying: bool, settle_ms: u64, shutdowns: usize) -> (mycelium_sim::Trace, bool) {
    use mycelium::sim_seam::{install, take, SimContext};
    install(SimContext { kernel, sources: mycelium_sim::Sources::seeded(13, 1_700_000_000_000), node: "n1".into(), offsets: Default::default() });
    if replaying {
        mycelium::sim_seam::pause_clock_for_replay();
    }
    let mut cfg = mycelium::GossipConfig::auto();
    cfg.bind_port = port;
    let a = mycelium::GossipAgent::new(mycelium::NodeId::new("127.0.0.1", port).unwrap(), cfg);
    a.start().await.unwrap();
    mycelium::sim_seam::sleep_ms("test/settle", settle_ms).await;
    match shutdowns {
        1 => a.shutdown().await,
        _ => { tokio::join!(a.shutdown(), a.shutdown()); }
    }
    if replaying {
        mycelium::sim_seam::resume_clock_after_replay();
    }
    let ctx = take().expect("the kernel this thread ran under");
    if replaying { assert_eq!(mycelium::sim_seam::waits_not_recorded(), NEVER_COMPLETED, "a wait the recording does not have"); }
    (ctx.kernel.trace().clone(), ctx.kernel.is_exhausted())
}

/// **A longer run**, past the heartbeat's grace: every loop of a node has waited several times when it is shut down, on a runner held for
/// a second at the top of the shutdown, longer than most loops' periods. The replay consumes the whole recording.
#[tokio::test]
async fn a_node_shut_down_late_on_a_loaded_runner_replays() {
    let _disarm = Disarm;
    mycelium::test_util::hold_before_shutdown(Some((1_000, 5)));
    let port = mycelium::test_util::alloc_port();
    let (trace, _) = one_node(mycelium_sim::Kernel::recording(), port, false, 5_600, 1).await;
    assert_the_fences_frame_the_shutdown(&trace, "n1");
    assert!(trace.entries().iter().any(|c| c.stream == TICK && c.request.starts_with("tick(")), "the ticker ticked:\n{}", trace.to_text());
    let choices = trace.len();
    let (_, exhausted) = one_node(mycelium_sim::Kernel::replaying(trace), port, true, 5_600, 1).await;
    assert!(exhausted, "the replay consumed all {choices} recorded choices");
}

/// **Two shutdowns at once** record a pair of fences each, and replay.
#[tokio::test]
async fn two_shutdowns_at_once_replay() {
    let port = mycelium::test_util::alloc_port();
    let (trace, _) = one_node(mycelium_sim::Kernel::recording(), port, false, 300, 2).await;
    let fences = trace.entries().iter().filter(|c| c.request == "stop(0ms)").count();
    assert_eq!(fences, 4, "two fences for each:\n{}", trace.to_text());
    let (_, exhausted) = one_node(mycelium_sim::Kernel::replaying(trace.clone()), port, true, 300, 2).await;
    assert!(exhausted, "the replay consumed the recording:\n{}", trace.to_text());
}
