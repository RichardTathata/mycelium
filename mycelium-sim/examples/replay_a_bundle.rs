//! Play yesterday's run again, and see which decision a change would have altered.
//!
//! The depot of the Food-Rescue Co-op looks through its offers each evening: what can still be collected, and what is too
//! old? The answer depends on the clock. The program records one such evening into a folder, plays it again, and then plays
//! it with a mistake in the code. It names the first decision that comes out differently.
//!
//! Page: docs/examples/replay-a-bundle.md
//!
//! Run:  cargo run -p mycelium-sim --example replay_a_bundle

use mycelium_sim::bundle::Bundle;
use mycelium_sim::seams::{FsOutcome, Seams, Sources};
use mycelium_sim::{Divergence, Kernel};

/// An offer that waits for a van, and until when it may be collected.
struct Offer {
    what: &'static str,
    collect_by_ms: u64,
}

const OFFERS: [Offer; 3] = [
    Offer { what: "bread", collect_by_ms: 1_789_000_000_020 },
    Offer { what: "vegetables", collect_by_ms: 1_789_000_000_000 },
    Offer { what: "tins", collect_by_ms: 1_789_000_100_000 },
];

/// A van may be this late.
const GRACE_MS: u64 = 30_000;

// ANCHOR: sweep
/// The evening's round. What it decides by comes in through `seams`, and what it does goes out through them.
fn sweep(seams: &mut Seams<'_>, grace_ms: u64) -> Result<Vec<String>, Divergence> {
    let now = seams.wall_now_ms()?;
    let mut lines = Vec::new();
    for offer in &OFFERS {
        let in_time = now <= offer.collect_by_ms + grace_ms;
        let line = format!("{}: {}", offer.what, if in_time { "collect" } else { "too old" });
        seams.fs("evening.log", "write_all", line.as_bytes(), 0, false, || FsOutcome::Ok(line.len()))?;
        lines.push(line);
    }
    Ok(lines)
}
// ANCHOR_END: sweep

// ANCHOR: run
/// One evening under `kernel`, which records what happens or hands back what was recorded.
fn evening(mut kernel: Kernel, grace_ms: u64) -> (Kernel, Result<Vec<String>, Divergence>) {
    let mut sources = Sources::seeded(7, 1_789_000_000_010); // the clock of that evening
    let result = sweep(&mut Seams::new(&mut kernel, &mut sources, "depot"), grace_ms);
    (kernel, result)
}
// ANCHOR_END: run

fn main() {
    let folder = std::env::temp_dir().join(format!("replay-a-bundle-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&folder);

    // ── record ──────────────────────────────────────────────────────────────
    // ANCHOR: record
    let (kernel, that_evening) = evening(Kernel::recording(), GRACE_MS);
    let that_evening = that_evening.expect("a recording departs from nothing");
    Bundle::new(kernel.trace().clone())
        .witnessed_by("a van may be half a minute late", None::<String>)
        .write(&folder)
        .expect("the folder is written");
    // ANCHOR_END: record
    println!("recorded  {} decisions: {}", kernel.trace().len(), that_evening.join(", "));
    let mut files: Vec<String> = std::fs::read_dir(&folder).unwrap().map(|f| f.unwrap().file_name().into_string().unwrap()).collect();
    files.sort();
    assert!(files.iter().any(|f| f == "build.json") && files.iter().any(|f| f == "witness.json"), "{files:?}");
    println!("kept      {}", files.join(", "));

    // ── play it again ───────────────────────────────────────────────────────
    // ANCHOR: replay
    let bundle = Bundle::read(&folder).expect("the folder reads back");
    let (kernel, again) = evening(Kernel::replaying(bundle.trace.clone()), GRACE_MS);
    assert_eq!(again.as_ref().ok(), Some(&that_evening), "the same decisions, and the same answer");
    assert_eq!(kernel.position(), bundle.trace.len(), "every recorded decision was used");
    // ANCHOR_END: replay
    println!("again     the same {} decisions, from the folder: no clock was read", kernel.position());

    // ── play it with a mistake ──────────────────────────────────────────────
    // ANCHOR: mistake
    // Somebody forgets that a van may be late.
    let (_, changed) = evening(Kernel::replaying(bundle.trace.clone()), 0);
    let first = changed.expect_err("the log of the evening comes out differently");
    // ANCHOR_END: mistake
    assert_eq!(first.seq, 3, "the vegetables, after the clock (1) and the bread (2)");
    println!("a mistake the first decision that differs is number {}, the line about the {}", first.seq, OFFERS[first.seq as usize - 2].what);

    // ── and with the mistake mended ─────────────────────────────────────────
    let (_, mended) = evening(Kernel::replaying(bundle.trace), GRACE_MS);
    assert_eq!(mended.ok(), Some(that_evening));
    println!("mended    the same folder plays through again");

    let _ = std::fs::remove_dir_all(&folder);
    println!("\nreplay_a_bundle: PASS");
}
