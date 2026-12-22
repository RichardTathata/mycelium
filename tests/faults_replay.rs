//! The `replay` class of `mycelium test --faults` (adopter-surface X6), which exists only under `sim`: a fleet
//! built from a declaration, recorded under the kernel, replayed with the clock paused, and compared decision for
//! decision. Its own binary because `sim` turns the seams on for the whole crate. Beside it, the tally heartbeat's
//! recorded stop (#913): pinned on the class's fresh recording, and on one node stopped in the ticker's phase.
#![cfg(feature = "sim")]

use mycelium::faults::{run, Class, ClassState, Options};
use mycelium::wire_check::{CheckOptions, Unit};

#[test]
fn the_replay_class_replays_the_fleet_decision_for_decision() {
    let units = vec![Unit {
        name: "p".into(),
        config: mycelium::NodeCapabilityConfig::from_toml_str("principal = \"p\"\n[[capability]]\nns = \"demo\"\nname = \"thing\"\nttl_secs = 5\n").unwrap(),
    }];
    let opts = Options { classes: vec![Class::Replay], seed: 11, ..Default::default() };
    let report = run(&units, &[], &CheckOptions::default(), &opts).expect("the run");
    let c = &report.classes[0];
    assert_eq!(c.state, ClassState::Passed, "{}", report.render());
    assert_eq!(c.checks.len(), 2, "two checks for the one unit: {}", report.render());
    assert!(c.checks.iter().all(|k| k.ok == Some(true)), "{}", report.render());
    assert_eq!(report.exit_code(), 0);
}

/// The tally heartbeat's two streams (`src/agent/fleet_history.rs`).
const GRACE: &str = "ae/tally-heartbeat-grace";
const TICK: &str = "ae/tally-heartbeat";

/// **One node's recorded shutdown holds the heartbeat's stop once, last, and at the head of shutdown** (#913): one
/// `stop(0ms)` on the heartbeat's streams, nothing on either after it, and no wait between it and the next channel
/// send (the sweep's first, in the same synchronous section) — so the stop sits before that send and before
/// `shutdown-flush`. Shutdown records the stop where it asks; the heartbeat takes no wait after the ask. Returns the
/// stream the stop is on.
fn assert_the_heartbeats_stop_heads_shutdown(trace: &mycelium_sim::Trace, node: &str) -> String {
    use mycelium_sim::trace::ChoiceKind;
    let lines = || trace.entries().iter().filter(|c| c.node.as_deref() == Some(node)).map(|c| c.to_line()).collect::<Vec<_>>().join("\n");
    let own: Vec<_> = trace.entries().iter().filter(|c| c.node.as_deref() == Some(node)).collect();
    let heartbeat: Vec<_> = own.iter().filter(|c| c.stream == GRACE || c.stream == TICK).collect();
    assert!(!heartbeat.is_empty(), "{node}: the heartbeat (gateway and tls) is a recorded stream:\n{}", lines());
    let stops = heartbeat.iter().filter(|c| c.request == "stop(0ms)").count();
    assert_eq!(stops, 1, "{node}: one recorded stop on the heartbeat's streams:\n{}", lines());
    let last = heartbeat.last().expect("not empty");
    assert_eq!(last.request, "stop(0ms)", "{node}: nothing on the heartbeat's streams after its stop:\n{}", lines());
    let at = own.iter().position(|c| c.seq == last.seq).expect("the stop is the node's");
    let send = own[at + 1..].iter().position(|c| c.kind == ChoiceKind::Chan).map(|i| at + 1 + i)
        .unwrap_or_else(|| panic!("{node}: the sweep sends after the stop:\n{}", lines()));
    assert!(own[at + 1..send].iter().all(|c| c.kind != ChoiceKind::Timer),
        "{node}: no wait between the stop and the sweep's first send, so both are in shutdown's synchronous section:\n{}", lines());
    if let Some(flush) = own.iter().position(|c| c.stream == "shutdown-flush") {
        assert!(at < flush && send < flush, "{node}: the stop and the sweep's first send come before `shutdown-flush`:\n{}", lines());
    }
    last.stream.clone()
}

/// **The replay class's recording, pinned for its shape** (#913's review, M3), on a fresh recording each run: every
/// started node records the heartbeat's stop once, last of its heartbeat's choices, and at the head of shutdown. The
/// class writes each recording's trace into its directory, which `keep` leaves in place.
#[test]
fn the_replay_class_records_each_nodes_heartbeat_stop_once_last_and_at_the_head_of_shutdown() {
    let units = vec![Unit {
        name: "p".into(),
        config: mycelium::NodeCapabilityConfig::from_toml_str("principal = \"p\"\n[[capability]]\nns = \"demo\"\nname = \"thing\"\nttl_secs = 5\n").unwrap(),
    }];
    let opts = Options { classes: vec![Class::Replay], seed: 11, keep: true, ..Default::default() };
    let report = run(&units, &[], &CheckOptions::default(), &opts).expect("the run");
    let kept = report.kept.clone().expect("keep names the run's directory");
    let started = report.classes[0].checks.iter().filter(|k| k.name.contains("is recorded under the kernel") && k.ok == Some(true)).count();
    assert_eq!(started, units.len(), "every unit's node was recorded: {}", report.render());
    for i in 0..units.len() {
        let path = kept.join("replay").join(format!("node-{i}.choices.trace"));
        let text = std::fs::read_to_string(&path).unwrap_or_else(|e| panic!("{}: {e}", path.display()));
        let trace = mycelium_sim::Trace::parse(&text).expect("the recorded trace parses");
        assert_the_heartbeats_stop_heads_shutdown(&trace, &format!("node-{i}"));
    }
    let _ = std::fs::remove_dir_all(&kept);
}

/// One node recorded (or replayed) for `settle_ms`, then shut down `shutdowns` times at once. Past 5,000 ms the
/// heartbeat's grace (no peer) has ended and its stop is in the ticker's phase. Every wait goes through the timer seam,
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
    (ctx.kernel.trace().clone(), ctx.kernel.is_exhausted())
}

/// **A stop in the ticker's phase** (#913's review, M3): no checked-in replay reaches it. Recorded past the grace, the
/// node's stop is on the ticker's stream (`stop_point(TICK_STREAM)`, phase `TICKING`), once, last and at the head of
/// shutdown, and the replay consumes the whole recording.
#[tokio::test]
async fn a_heartbeat_stopped_in_its_ticker_phase_records_the_stop_there_and_replays() {
    let port = mycelium::test_util::alloc_port();
    let (trace, _) = one_node(mycelium_sim::Kernel::recording(), port, false, 5_600, 1).await;
    assert_eq!(assert_the_heartbeats_stop_heads_shutdown(&trace, "n1"), TICK, "stopped in the ticker's phase:\n{}", trace.to_text());
    assert!(trace.entries().iter().any(|c| c.stream == TICK && c.request.starts_with("tick(")), "the ticker ticked:\n{}", trace.to_text());
    let choices = trace.len();
    let (_, exhausted) = one_node(mycelium_sim::Kernel::replaying(trace), port, true, 5_600, 1).await;
    assert!(exhausted, "the replay consumed all {choices} recorded choices");
}

/// **Two shutdowns at once record one stop** (#913's review, L7): the stop takes the heartbeat's phase rather than
/// reading it, so the second finds none. Seen failing with a `load` first: two `stop(0ms)`.
#[tokio::test]
async fn two_shutdowns_at_once_record_one_heartbeat_stop() {
    let port = mycelium::test_util::alloc_port();
    let (trace, _) = one_node(mycelium_sim::Kernel::recording(), port, false, 300, 2).await;
    let stops = trace.entries().iter().filter(|c| (c.stream == GRACE || c.stream == TICK) && c.request == "stop(0ms)").count();
    assert_eq!(stops, 1, "one stop:\n{}", trace.to_text());
}
