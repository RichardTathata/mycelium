//! `mycelium_model::feed`, run: the order "list first, then the end" explored in full, and each other order seen losing an item.

use mycelium_model::feed::{EQUAL, Fault, FeedModel, LATE};
use stateright::{Checker, Model};

fn check(fault: Fault, works: [bool; 2], drops: u8, losses: u8) -> impl Checker<FeedModel> {
    FeedModel { fault, works, drops, losses }.checker().threads(4).spawn_bfs().join()
}

#[test]
fn with_the_list_first_the_two_stores_are_equal_at_rest() {
    for (works, drops, losses, states) in [([false, true], 0, 1, 51500), ([true, true], 0, 1, 2648462), ([false, true], 2, 0, 560311), ([true, true], 1, 0, 9001322)] {
        let run = check(Fault::None, works, drops, losses);
        eprintln!("model feed {works:?}, {drops} drops, {losses} losses: {} distinct states", run.unique_state_count());
        run.assert_no_discovery(EQUAL);
        run.assert_properties();
        assert!(run.discovery(LATE).is_some());
        assert_eq!(run.unique_state_count(), states, "{works:?}, {drops}, {losses}: the bound moved");
    }
}

#[test]
fn planted_every_other_order_loses_an_item() {
    for (fault, works, drops, losses) in [
        (Fault::EndBeforeList, [false, true], 0, 0),
        (Fault::OwnEndBeforeList, [true, true], 0, 0),
        (Fault::OnlyTheirEnd, [true, true], 0, 0),
        (Fault::SilentDrop, [false, true], 1, 0),
        (Fault::AnswerTakesNewer, [false, true], 0, 0),
        (Fault::BeginClears, [false, true], 0, 0),
        (Fault::EntryGoneWhenSent, [false, true], 0, 1),
    ] {
        let run = check(fault, works, drops, losses);
        let found = run.discovery(EQUAL);
        eprintln!("planted {fault:?}: {:?}", found.map(|p| p.into_actions()));
        assert!(run.discovery(EQUAL).is_some(), "{fault:?} breaks nothing");
    }
}
