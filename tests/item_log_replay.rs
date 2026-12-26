//! The item log under the replay kernel: every effect it asks of the disk while it runs is recorded, and a replay in an empty
//! directory makes the same decisions, the same ids and the same bytes, a failure included that it does not have itself.
#![cfg(feature = "sim")]

use mycelium::item_ledger::{Body, Fingerprint, LogConfig, LogError, Stored, Store, TooLong, put_part, take_part};
use mycelium::sim_seam::{self, SimContext};
use mycelium_sim::{Kernel, Sources};
use std::path::{Path, PathBuf};

#[derive(Clone, Debug, PartialEq)]
struct Text(String);
impl Body for Text {
    fn fingerprint(&self) -> Fingerprint {
        Fingerprint::of(&[self.0.as_bytes()])
    }
    fn size(&self) -> usize {
        self.0.len()
    }
}
impl Stored for Text {
    fn encode(&self, out: &mut Vec<u8>) -> Result<(), TooLong> {
        put_part(out, self.0.as_bytes())
    }
    fn decode(mut bytes: &[u8], _: Fingerprint) -> Option<Self> {
        String::from_utf8(take_part(&mut bytes)?.to_vec()).ok().map(Text)
    }
}

/// Work with a store: puts, an advance, completions, syncs, a rewrite that fails if `new` is a directory, and one that does
/// not. What each step answered, and what the log's files hold in the end.
fn run(dir: &Path, in_the_way: bool) -> (Vec<String>, Vec<(String, Vec<u8>)>) {
    let mut said = Vec::new();
    let (store, opening) = Store::<Text>::open("10.0.0.1:7000", Some(&LogConfig::new(dir, "tuple/orders"))).unwrap();
    said.push(format!("{:?}", opening.history));
    let log = store.log().unwrap();
    let tickets: Vec<_> = (0..5).map(|i| store.put(Text(format!("item {i}"))).unwrap()).collect();
    log.sync().unwrap();
    store.finish(tickets[0].at).unwrap();
    said.push(store.advance(tickets[1].at, Text("up".into())).unwrap().at.to_string());
    if in_the_way {
        std::fs::create_dir(dir.join("new")).unwrap();
    }
    let failed = log.rewrite();
    assert!(matches!(failed, Err(LogError::Io { .. })), "{failed:?}");
    if in_the_way {
        std::fs::remove_dir(dir.join("new")).unwrap();
    }
    said.push(format!("{:?}", log.rewrite().unwrap()));
    said.push(store.put(Text("last".into())).unwrap().at.to_string());
    log.sync().unwrap();
    said.push(store.read(|l, _| format!("{:x} {:?}", l.digest(), l.live().map(|(t, _)| t.at.to_string()).collect::<Vec<_>>())));
    drop(store);
    let mut files: Vec<(String, Vec<u8>)> = std::fs::read_dir(dir).unwrap().map(|e| e.unwrap()).map(|e| (e.file_name().into_string().unwrap(), std::fs::read(e.path()).unwrap())).filter(|f| f.0.starts_with("log-")).collect();
    files.sort();
    (said, files)
}

fn dir(name: &str) -> PathBuf {
    let d = std::env::temp_dir().join(format!("mycelium-item-log-replay-{name}-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&d);
    d
}

fn install(kernel: Kernel, seed: u64) {
    sim_seam::install(SimContext { kernel, sources: Sources::seeded(seed, 1_789_000_000_000), node: "n1".into(), offsets: Default::default() });
}

#[test]
fn a_recorded_run_of_the_item_log_replays_with_its_ids_its_bytes_and_its_failure() {
    let (first, second) = (dir("recorded"), dir("replayed"));
    install(Kernel::recording(), 9);
    let recorded = run(&first, true);
    let trace = sim_seam::take().unwrap().kernel.trace().clone();
    install(Kernel::replaying(trace), 10);
    assert!(sim_seam::is_replaying());
    let replayed = run(&second, false);
    assert!(sim_seam::take().unwrap().kernel.is_exhausted(), "every recorded choice was asked for");
    assert_eq!(replayed, recorded);
    assert_eq!(recorded.1.len(), 1);
    std::fs::remove_dir_all(&first).unwrap();
    std::fs::remove_dir_all(&second).unwrap();
}
