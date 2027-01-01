//! The log on a disk that fails and loses power, and on a real one.

use super::disk::{Disk, DiskFile};
use super::*;
use std::collections::BTreeMap;
use std::io;
use std::path::PathBuf;
use std::sync::atomic::{AtomicUsize, Ordering::SeqCst};
use std::sync::{Arc, Mutex, MutexGuard};

#[derive(Clone, Debug, PartialEq, Eq)]
pub(super) struct Text(pub String);
impl Body for Text {
    fn fingerprint(&self) -> Fingerprint {
        let mut print = [0; 16];
        self.0.bytes().zip(&mut print).for_each(|(b, p)| *p = b);
        print[8..].copy_from_slice(&(self.0.len() as u64).to_be_bytes());
        Fingerprint(print)
    }
    fn size(&self) -> usize {
        self.0.len()
    }
}
impl Stored for Text {
    fn encode(&self, out: &mut Vec<u8>) -> Result<(), TooLong> {
        if let Some(meanwhile) = MEANWHILE.take() {
            meanwhile();
        }
        put_part(out, self.0.as_bytes())
    }
    fn decode(mut bytes: &[u8], print: Fingerprint) -> Option<Self> {
        let text = Text(String::from_utf8(take_part(&mut bytes)?.to_vec()).ok()?);
        (bytes.is_empty() && text.fingerprint() == print).then_some(text)
    }
}
std::thread_local! {
    /// Happens once, when this thread next encodes a content: a change is accepted then, and not yet written.
    static MEANWHILE: std::cell::Cell<Option<Box<dyn FnOnce()>>> = const { std::cell::Cell::new(None) };
}
fn text(s: &str) -> Text {
    Text(s.into())
}

struct Rng(u64);
impl Rng {
    fn below(&mut self, n: u64) -> u64 {
        self.0 = self.0.wrapping_add(0x9E37_79B9_7F4A_7C15);
        let mut z = self.0;
        z = (z ^ (z >> 30)).wrapping_mul(0xBF58_476D_1CE4_E5B9);
        z = (z ^ (z >> 27)).wrapping_mul(0x94D0_49BB_1331_11EB);
        (z ^ (z >> 31)) % n
    }
}

// ── a disk that fails and loses power ──

#[derive(Clone, Debug)]
enum Dirty {
    Write(usize, Vec<u8>),
    Cut(usize),
}
#[derive(Clone, Debug, Default)]
struct Node {
    /// What a reader sees, and what a sync has put on the platter.
    seen: Vec<u8>,
    kept: Vec<u8>,
    dirty: Vec<Dirty>,
}
#[derive(Clone, Debug, Default)]
struct Files {
    nodes: Vec<Node>,
    names: BTreeMap<String, usize>,
    /// The names a power loss leaves: `kept`, and any of the changes since: a name that is there now, or is gone.
    kept: BTreeMap<String, usize>,
    changes: Vec<Vec<(String, Option<usize>)>>,
    /// Effects asked for so far, by what they are.
    asked: Vec<String>,
    dead: bool,
}
/// What happens at an effect: nothing; it fails, having written part of what it should; the power goes, likewise.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) enum Fault {
    None,
    Fails,
    PowerLoss,
}
type Plan = Box<dyn FnMut(usize, &str) -> Fault + Send>;
type Hook = Arc<dyn Fn(&str) + Send + Sync>;

/// A disk in memory. The files outlive it: [`after_power_loss`](Mem::after_power_loss) makes another of what is left.
#[derive(Clone)]
pub(super) struct Mem {
    /// Bytes read so far.
    read: Arc<std::sync::atomic::AtomicU64>,
    files: Arc<Mutex<Files>>,
    plan: Arc<Mutex<Plan>>,
    /// What is larger than this does not fit any more.
    full: Arc<Mutex<Option<usize>>>,
    hook: Arc<Mutex<Option<Hook>>>,
}
struct MemFile {
    disk: Mem,
    node: usize,
}
impl MemFile {
    /// What the file is called now: a handle outlives a rename.
    fn name(&self) -> String {
        self.disk.files().names.iter().find(|n| *n.1 == self.node).map_or("gone".into(), |n| n.0.clone())
    }
}
/// How much of what was not synced is there after a power loss: none, all, or each sector of 512 bytes by itself, in any
/// order, with zeros where one is missing.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) enum Left {
    Nothing,
    All,
    Some(u64),
}

impl Mem {
    pub(super) fn new() -> Mem {
        Mem::of(Files::default())
    }
    fn of(files: Files) -> Mem {
        Mem { read: Arc::default(), files: Arc::new(Mutex::new(files)), plan: Arc::new(Mutex::new(Box::new(|_, _| Fault::None))), full: Arc::default(), hook: Arc::default() }
    }
    pub(super) fn plan(&self, plan: impl FnMut(usize, &str) -> Fault + Send + 'static) {
        *self.plan.lock().unwrap() = Box::new(plan);
    }
    pub(super) fn full(&self, fits: Option<usize>) {
        *self.full.lock().unwrap() = fits;
    }
    pub(super) fn hook(&self, hook: impl Fn(&str) + Send + Sync + 'static) {
        *self.hook.lock().unwrap() = Some(Arc::new(hook));
    }
    fn files(&self) -> MutexGuard<'_, Files> {
        self.files.lock().unwrap()
    }
    fn asked(&self) -> Vec<String> {
        self.files().asked.clone()
    }
    /// One effect. `part` is done if it fails, `all` if not.
    fn effect(&self, what: String, part: impl FnOnce(&mut Files), all: impl FnOnce(&mut Files)) -> io::Result<()> {
        let hook = self.hook.lock().unwrap().clone();
        if let Some(hook) = hook {
            hook(&what);
        }
        let mut f = self.files.lock().unwrap();
        if f.dead {
            return Err(io::Error::other("no power"));
        }
        let fault = (self.plan.lock().unwrap())(f.asked.len(), &what);
        f.asked.push(what);
        match fault {
            Fault::None => all(&mut f),
            // what a sync had not finished may be there or not, as before it
            Fault::PowerLoss if f.asked.last().is_some_and(|w| w.starts_with("sync")) => {}
            _ => part(&mut f),
        }
        f.dead = fault == Fault::PowerLoss;
        if fault == Fault::None { Ok(()) } else { Err(io::Error::from(io::ErrorKind::StorageFull)) }
    }
    /// The process is gone and the machine is not: all that was written is there.
    pub(super) fn after_a_kill(&self) -> Mem {
        Mem::of(Files { dead: false, asked: vec![], ..self.files().clone() })
    }
    pub(super) fn after_power_loss(&self, left: Left) -> Mem {
        let f = self.files().clone();
        let mut r = Rng(if let Left::Some(seed) = left { seed } else { 0 });
        let names = match left {
            Left::Nothing => f.kept.clone(),
            Left::All => f.names.clone(),
            Left::Some(_) => {
                let mut names = f.kept.clone();
                for (name, now) in f.changes.iter().filter(|_| r.below(2) == 0).flatten() {
                    match now {
                        Some(node) => names.insert(name.clone(), *node),
                        None => names.remove(name),
                    };
                }
                names
            }
        };
        let nodes = f.nodes.iter().map(|n| {
            let mut now = n.kept.clone();
            for d in &n.dirty {
                match (d, left) {
                    (_, Left::Nothing) => {}
                    (Dirty::Cut(len), Left::All) => now.truncate(*len),
                    (Dirty::Cut(len), Left::Some(_)) => if r.below(2) == 0 { now.truncate(*len) },
                    (Dirty::Write(at, bytes), _) => {
                        let mut from = 0;
                        while from < bytes.len() {
                            let to = bytes.len().min(from + 512 - (at + from) % 512);
                            if left == Left::All || r.below(2) == 0 {
                                if now.len() < at + to {
                                    now.resize(at + to, 0);
                                }
                                now[at + from..at + to].copy_from_slice(&bytes[from..to]);
                            }
                            from = to;
                        }
                    }
                }
            }
            Node { seen: now.clone(), kept: now, dirty: vec![] }
        }).collect();
        Mem::of(Files { nodes, names: names.clone(), kept: names, ..Files::default() })
    }
    /// The newest log, with one byte in it changed.
    pub(super) fn with_a_byte_changed(&self, at: usize) -> Mem {
        let mut files = self.files().clone();
        let node = *files.names.iter().rev().find(|(n, _)| n.starts_with("log-")).unwrap().1;
        files.nodes[node].seen[at] ^= 1;
        files.nodes[node].kept = files.nodes[node].seen.clone();
        Mem::of(files)
    }
    fn bytes(&self, name: &str) -> Vec<u8> {
        let f = self.files();
        f.nodes[f.names[name]].seen.clone()
    }
    /// A disk with these files, all of it kept.
    fn with(files: &[(&str, Vec<u8>)]) -> Mem {
        let nodes = files.iter().map(|(_, b)| Node { seen: b.clone(), kept: b.clone(), dirty: vec![] }).collect();
        let names: BTreeMap<String, usize> = files.iter().enumerate().map(|(i, (n, _))| (n.to_string(), i)).collect();
        Mem::of(Files { nodes, kept: names.clone(), names, ..Files::default() })
    }
    pub(super) fn names(&self) -> Vec<String> {
        self.files().names.keys().cloned().collect()
    }
}

impl Files {
    fn renamed(&mut self, change: impl FnOnce(&mut BTreeMap<String, usize>)) {
        let was = self.names.clone();
        change(&mut self.names);
        let names: std::collections::BTreeSet<&String> = was.keys().chain(self.names.keys()).collect();
        self.changes.push(names.into_iter().filter(|n| was.get(*n) != self.names.get(*n)).map(|n| (n.clone(), self.names.get(n).copied())).collect());
    }
}

impl Disk for Mem {
    fn list(&self) -> io::Result<Vec<String>> {
        Ok(self.names())
    }
    fn create(&self, name: &str) -> io::Result<Arc<dyn DiskFile>> {
        self.effect(format!("create {name}"), |_| {}, |f| {
            f.nodes.push(Node::default());
            let node = f.nodes.len() - 1;
            f.renamed(|n| {
                n.insert(name.into(), node);
            });
        })?;
        self.open(name)
    }
    fn open(&self, name: &str) -> io::Result<Arc<dyn DiskFile>> {
        let node = *self.files().names.get(name).ok_or(io::ErrorKind::NotFound)?;
        Ok(Arc::new(MemFile { disk: self.clone(), node }))
    }
    fn rename(&self, from: &str, to: &str) -> io::Result<()> {
        if !self.files().names.contains_key(from) {
            return Err(io::ErrorKind::NotFound.into());
        }
        self.effect(format!("rename {from} {to}"), |_| {}, |f| f.renamed(|n| {
            let node = n.remove(from).unwrap();
            n.insert(to.into(), node);
        }))
    }
    fn remove(&self, name: &str) -> io::Result<()> {
        if !self.files().names.contains_key(name) {
            return Err(io::ErrorKind::NotFound.into());
        }
        self.effect(format!("remove {name}"), |_| {}, |f| f.renamed(|n| {
            n.remove(name);
        }))
    }
    fn sync_names(&self) -> io::Result<()> {
        self.effect("sync names".into(), |_| {}, |f| {
            f.kept = f.names.clone();
            f.changes.clear();
        })
    }
}

impl DiskFile for MemFile {
    fn len(&self) -> io::Result<u64> {
        Ok(self.disk.files().nodes[self.node].seen.len() as u64)
    }
    fn read(&self, at: u64, buf: &mut [u8]) -> io::Result<()> {
        let f = self.disk.files();
        let from = f.nodes[self.node].seen.get(at as usize..at as usize + buf.len()).ok_or(io::ErrorKind::UnexpectedEof)?;
        buf.copy_from_slice(from);
        self.disk.read.fetch_add(buf.len() as u64, std::sync::atomic::Ordering::SeqCst);
        Ok(())
    }
    fn append(&self, bytes: &[u8]) -> io::Result<()> {
        let write = |bytes: &[u8]| {
            let (node, bytes) = (self.node, bytes.to_vec());
            move |f: &mut Files| {
                let n = &mut f.nodes[node];
                n.dirty.push(Dirty::Write(n.seen.len(), bytes.clone()));
                n.seen.extend(bytes);
            }
        };
        if self.disk.full.lock().unwrap().is_some_and(|fits| bytes.len() > fits) {
            self.disk.effect(format!("write a part of {}", self.name()), |_| {}, write(&bytes[..bytes.len() / 2]))?;
            return Err(io::Error::from(io::ErrorKind::StorageFull));
        }
        self.disk.effect(format!("write {}", self.name()), write(&bytes[..bytes.len() / 2]), write(bytes))
    }
    fn sync(&self) -> io::Result<()> {
        // a sync that fails has lost what it could not write, and the next one knows nothing of it
        self.disk.effect(format!("sync {}", self.name()), |f| f.nodes[self.node].dirty.clear(), |f| {
            let n = &mut f.nodes[self.node];
            n.dirty.clear();
            n.kept = n.seen.clone();
        })
    }
    fn cut(&self, len: u64) -> io::Result<()> {
        self.disk.effect(format!("cut {}", self.name()), |_| {}, |f| {
            let n = &mut f.nodes[self.node];
            n.dirty.push(Dirty::Cut(len as usize));
            n.seen.truncate(len as usize);
        })
    }
}

// ── running a store on it ──

const NODE: &str = "10.0.0.1:7000";
fn config() -> LogConfig {
    LogConfig { fleet: Some([7; 32]), ..LogConfig::new("/log", "tuple/orders") }
}
pub(super) fn try_open(disk: &Mem) -> Result<(Store<Text>, Opening), LogError> {
    Log::open_on(Arc::new(disk.clone()), &config(), None).map(|o| Store::with(NODE, o))
}
fn open(disk: &Mem) -> (Store<Text>, Opening) {
    try_open(disk).expect("the log opens")
}
type Known = BTreeMap<ItemId, Value>;
fn known(store: &Store<Text>) -> Known {
    store.read(|l, _| {
        let live = l.live().map(|(t, _)| (t.at.id, t.value()));
        let done = l.done().flat_map(|r| (0..r.count()).map(move |k| (ItemId::new(r.first().term(), r.first().counter() + k).unwrap(), Value { hop: r.hop(), standing: Standing::Done })));
        live.chain(done).collect()
    })
}
/// Everything `low` knows, `high` knows, or something further on.
fn within(low: &Known, high: &Known) -> bool {
    low.iter().all(|(id, v)| high.get(id) >= Some(v))
}

/// What a run told its callers.
#[derive(Default, Debug)]
struct Told {
    /// Held at the last sync that succeeded: must outlive a power loss.
    synced: Known,
    /// Held at the end: all of it was written.
    held: Known,
    /// Every value ever asked for: nothing else may ever be read back.
    asked: Vec<(ItemId, Value)>,
}
/// Work on a store, the same for a seed. Refusals are taken as they come.
fn work(store: &Store<Text>, seed: u64, steps: usize, told: &mut Told) {
    let mut r = Rng(seed);
    for step in 0..steps {
        let some = |r: &mut Rng| store.read(|l, _| l.live().map(|(t, _)| t.at).nth(r.below(l.live_len().max(1) as u64) as usize));
        let body = text(&"abcdefgh"[..1 + r.below(8) as usize].repeat(1 + r.below(90) as usize));
        let v = |hop, body: &Text| Value { hop, standing: Standing::Live(body.fingerprint()) };
        match r.below(8) {
            0..3 => {
                let b = body.clone();
                if let Ok(t) = store.put(body) { told.asked.push((t.at.id, v(0, &b))) } else {
                    // it was not told, but a power loss may still find it whole: any id of this term then stands for it
                    told.asked.extend(store.read(|_, ids| (0..steps as u32).filter_map(|c| ItemId::new(ids.term(), c)).map(|id| (id, v(0, &b))).collect::<Vec<_>>()));
                }
            }
            3 | 4 => if let Some(at) = some(&mut r) {
                told.asked.push((at.id, v(at.hop + 1, &body)));
                let _ = store.advance(at, body);
            },
            5 => if let Some(at) = some(&mut r) {
                told.asked.push((at.id, Value { hop: at.hop, standing: Standing::Done }));
                let _ = store.finish(at);
            },
            6 => {
                let before = known(store);
                if store.log().unwrap().sync().is_ok() {
                    told.synced = before;
                }
            }
            _ => if step % 3 == 0 {
                let before = known(store);
                if store.log().unwrap().rewrite().is_ok() {
                    told.synced = before;
                }
            },
        }
    }
    told.held = known(store);
}
fn nothing_new(now: &Known, told: &Told) {
    for (id, v) in now {
        assert!(told.asked.contains(&(*id, *v)), "{id} is {v:?}, which nobody asked for");
    }
}

/// The power goes at every effect that a run asks of the disk, with part of that effect done, and then again at every effect
/// of the opening after it. Whatever is left of what was not synced, in whatever order it got there:
/// what was synced is there; nothing is there that nobody asked for; and it is never taken for damage.
#[test]
fn a_power_loss_at_every_effect_loses_nothing_synced_and_is_no_damage() {
    let (mut cuts, mut runs, mut kinds) = (0, 0, std::collections::BTreeSet::new());
    for seed in 0..20 {
        let whole = Mem::new();
        work(&open(&whole).0, seed, 24, &mut Told::default());
        for stop in 0..whole.asked().len() {
            let (disk, mut told) = (Mem::new(), Told::default());
            disk.plan(move |n, _| if n == stop { Fault::PowerLoss } else { Fault::None });
            if let Ok((store, _)) = try_open(&disk) {
                work(&store, seed, 24, &mut told);
            }
            kinds.insert(whole.asked()[stop].split(' ').next().unwrap().to_string());
            for left in [Left::Nothing, Left::All].into_iter().chain((0..6).map(|k| Left::Some(seed * 1000 + stop as u64 * 10 + k))) {
                let after = disk.after_power_loss(left);
                let check = |opened: Result<(Store<Text>, Opening), LogError>, when: &str| {
                    let (store, opening) = opened.unwrap_or_else(|e| panic!("{seed}/{stop}/{left:?} {when}: {e}"));
                    assert_ne!(opening.history, History::Incomplete, "{seed}/{stop}/{left:?} {when}: a crash was taken for damage");
                    let now = known(&store);
                    assert!(within(&told.synced, &now), "{seed}/{stop}/{left:?} {when}: something synced is gone");
                    nothing_new(&now, &told);
                    (store, opening.cut.is_some(), now)
                };
                let steps = { let d = after.after_a_kill(); check(try_open(&d), "opened"); d.asked().len() };
                for again in 0..steps {
                    let d = after.after_a_kill();
                    d.plan(move |n, _| if n == again { Fault::PowerLoss } else { Fault::None });
                    assert!(try_open(&d).is_err() || again + 1 >= steps, "an opening goes on without power");
                    check(try_open(&d.after_power_loss(if again % 2 == 0 { left } else { Left::Nothing })), "opened after a second loss");
                }
                let (store, cut, now) = check(try_open(&after), "opened");
                cuts += usize::from(cut);
                runs += 1;
                // and it goes on: a rewrite reads all that the opening counted, and new work is written and read again
                store.log().unwrap().rewrite().unwrap();
                let t = store.put(text("after")).unwrap();
                store.log().unwrap().sync().unwrap();
                let (store, _) = open(&after.after_power_loss(Left::Nothing));
                assert!(within(&now, &known(&store)) && known(&store).contains_key(&t.at.id));
            }
        }
    }
    assert!(runs > 5_000 && cuts > 500, "{runs} runs, {cuts} cuts");
    assert_eq!(kinds.into_iter().collect::<Vec<_>>(), ["create", "remove", "rename", "sync", "write"], "the power went at each kind");
}

/// One effect fails, or every one from there on for a while, and the process goes on: what a store holds, its log says, and
/// nothing more is held than was written. Then the disk is well again, and so is the store.
#[test]
fn whatever_effect_fails_the_log_says_what_the_store_holds() {
    let mut refused = 0;
    for seed in 0..25 {
        let whole = Mem::new();
        work(&open(&whole).0, seed, 24, &mut Told::default());
        let all = whole.asked().len();
        for (from, long) in (0..all).flat_map(|n| [(n, 1), (n, 4), (n, usize::MAX - n)]) {
            let (disk, mut told) = (Mem::new(), Told::default());
            disk.plan(move |n, _| if (from..from.saturating_add(long)).contains(&n) { Fault::Fails } else { Fault::None });
            let Ok((store, _)) = try_open(&disk) else { continue };
            work(&store, seed, 24, &mut told);
            refused += usize::from(store.log().unwrap().refusing().is_some());
            let killed = open(&disk.after_a_kill()).0;
            assert_eq!(known(&killed), told.held, "{seed}: failing from {from} for {long}");
            nothing_new(&told.held, &told);
            // well again: at most a rewrite is needed
            disk.plan(|_, _| Fault::None);
            for _ in 0..130 {
                if store.maintain().is_ok() && store.log().unwrap().refusing().is_none() {
                    break;
                }
            }
            let t = store.put(text("well")).unwrap_or_else(|e| panic!("{seed}: after failing from {from} for {long}: {e}"));
            store.log().unwrap().sync().unwrap();
            let now = known(&open(&disk.after_power_loss(Left::Nothing)).0);
            assert!(now.contains_key(&t.at.id) && within(&told.held, &now));
        }
    }
    assert!(refused > 100, "{refused}");
}

/// A full disk: a put is refused with nothing held and nothing left in the file, and the first one that fits is taken.
#[test]
fn a_full_disk_refuses_a_change_and_needs_no_repair() {
    let disk = Mem::new();
    let (store, _) = open(&disk);
    let first = store.put(text("first")).unwrap();
    let before = (known(&store), disk.bytes("log-0000000000000001"));
    disk.plan(|_, what| if what.starts_with("write") { Fault::Fails } else { Fault::None });
    assert!(matches!(store.put(text("second")), Err(StoreError::Log(LogError::Io { .. }))));
    assert!(matches!(store.finish(first.at), Err(StoreError::Log(LogError::Io { .. }))));
    assert_eq!((known(&store), disk.bytes("log-0000000000000001")), before);
    assert_eq!(store.log().unwrap().refusing(), None);
    disk.plan(|_, _| Fault::None);
    store.finish(first.at).unwrap();
    // and where the part that was written cannot be taken back, nothing is written behind it
    disk.plan(|_, what| if what.starts_with("write") || what.starts_with("cut") { Fault::Fails } else { Fault::None });
    assert!(store.put(text("third")).is_err());
    disk.plan(|_, _| Fault::None);
    assert!(matches!(store.put(text("fourth")), Err(StoreError::Log(LogError::Refusing(_)))));
    assert!(store.maintain().unwrap().rewritten.is_some());
    store.put(text("fifth")).unwrap();
    assert_eq!(known(&open(&disk.after_a_kill()).0), known(&store));
}

/// After a sync that failed the kernel may have dropped the pages, and the next sync would succeed over the hole.
#[test]
fn a_failed_sync_refuses_changes_until_a_rewrite() {
    let disk = Mem::new();
    let (store, _) = open(&disk);
    let t = store.put(text("first")).unwrap();
    disk.plan(|_, what| if what.starts_with("sync log") { Fault::Fails } else { Fault::None });
    assert!(store.log().unwrap().sync().is_err());
    assert!(matches!(store.put(text("second")), Err(StoreError::Log(LogError::Refusing(_)))));
    disk.plan(|_, _| Fault::None);
    assert!(store.log().unwrap().sync().is_err(), "another sync does not mend it");
    store.maintain().unwrap();
    store.put(text("third")).unwrap();
    assert!(known(&open(&disk.after_power_loss(Left::Nothing)).0).contains_key(&t.at.id));
}

/// A disk that is full fails a write, and the file is as before. The log says so until as much fits again: what is smaller may fit, and
/// says nothing about the rest.
#[test]
fn a_full_disk_is_said_until_there_is_room() {
    let disk = Mem::new();
    let (store, _) = open(&disk);
    let accepts = || store.log().unwrap().accepts();
    let first = store.put(text("first")).unwrap();
    disk.full(Some(200));
    assert!(accepts(), "nobody has tried");
    assert!(store.put(Text("x".repeat(1_000))).is_err() && !accepts());
    store.put(text("small")).unwrap();
    store.maintain().unwrap();
    assert!(!accepts(), "a small one fits");
    disk.full(None);
    store.maintain().unwrap();
    assert!(accepts());
    store.finish(first.at).unwrap();
    assert_eq!(known(&open(&disk.after_a_kill()).0), known(&store), "what was tried left nothing behind");
}

/// A store that has not looked for longer than its view counts serves nobody: another may serve by now.
#[test]
fn a_store_whose_view_is_too_old_serves_nobody() {
    let (store, _) = open(&Mem::new());
    store.serves_until(u64::MAX);
    let [a, b] = ["a", "b"].map(|t| store.put(text(t)).unwrap().ticket.unwrap());
    assert_eq!(store.lease(&a, 1_000).unwrap(), Offer::Take);
    store.serves_until(0);
    let shut = |e: Option<StoreError>| matches!(e, Some(StoreError::Shut { .. }));
    assert!(shut(store.put(text("c")).err()) && shut(store.lease(&b, 1_000).err()));
    assert!(shut(store.finish(a.at).err()) && shut(store.advance(a.at, text("d")).err()));
}

/// A store whose log did not take a finish hands nothing out for a while, and one whose log refuses, nothing at all: it would be work for nothing.
#[test]
fn what_could_not_be_finished_is_not_handed_out() {
    let disk = Mem::new();
    let (store, _) = open(&disk);
    let tickets: Vec<Ticket> = (0..3).map(|i| store.put(text(&format!("{i}"))).unwrap().ticket.unwrap()).collect();
    disk.full(Some(1_000));
    assert!(store.put(Text("x".repeat(2_000))).is_err());
    assert_eq!(store.lease(&tickets[0], 1_000).unwrap(), Offer::Take, "a large item does not fit, and a finish does");
    disk.full(Some(0));
    assert!(store.finish(tickets[0].at).is_err() && store.lease(&tickets[1], 1_000).is_err());
    assert!(store.lease_first(|_| true, 1_000).is_err());
    let (store, _) = open(&disk.after_a_kill());
    assert_eq!(store.lease(&tickets[1], 1_000).unwrap(), Offer::Take);
}

/// The power goes while the room is tried. What was tried is behind the last record, and nothing of it is taken for one.
#[test]
fn what_was_tried_for_room_is_no_damage() {
    for left in [Left::Nothing, Left::All, Left::Some(1), Left::Some(2), Left::Some(3)] {
        let disk = Mem::new();
        let (store, _) = open(&disk);
        store.put(text("first")).unwrap();
        disk.full(Some(200));
        assert!(store.put(Text("x".repeat(3_000))).is_err());
        store.maintain().unwrap();
        disk.full(None);
        disk.plan(|_, what| if what.starts_with("cut") { Fault::PowerLoss } else { Fault::None });
        let _ = store.maintain();
        let (again, opening) = open(&disk.after_power_loss(left));
        assert_eq!((known(&again), opening.history), (known(&store), History::Whole), "{left:?}");
    }
}

/// A store with two items, one of them done, all synced and marked; its file, where each record ends, and how far a mark
/// reaches.
fn closed() -> (Mem, Vec<u8>, Known) {
    let disk = Mem::new();
    let (store, _) = open(&disk);
    for s in ["one", "two", "three"] {
        store.put(text(s)).unwrap();
    }
    let at = store.read(|l, _| l.live().next().unwrap().0.at);
    store.finish(at).unwrap();
    store.log().unwrap().sync().unwrap();
    let bytes = disk.bytes(FILE);
    (disk, bytes, known(&store))
}
const FILE: &str = "log-0000000000000001";
const HEAD: usize = 112;
/// Where the first change of a new file is: behind the head and the mark that covers it.
const FIRST: usize = HEAD + 24;

/// The file is cut short at every byte. Before what the mark covers, that is damage: all whole records are taken, the file
/// is kept as it was, and the store knows that its history is incomplete, also when it is opened again.
#[test]
fn a_file_cut_at_any_byte_gives_every_whole_record_and_says_what_is_missing() {
    let (_, bytes, all) = closed();
    let mut seen = [0; 3];
    for len in 0..bytes.len() {
        let disk = Mem::with(&[(FILE, bytes[..len].to_vec())]);
        let (store, opening) = open(&disk);
        let now = known(&store);
        assert!(within(&now, &all) && now.len() <= all.len());
        match opening.history {
            History::Incomplete => {
                seen[0] += 1;
                assert_eq!((opening.kept, disk.bytes("damaged-0000000000000001")), (vec![PathBuf::from("/log/damaged-0000000000000001")], bytes[..len].to_vec()));
                let (store, again) = open(&disk.after_power_loss(Left::Nothing));
                assert_eq!((known(&store), again.history, again.kept.len()), (now, History::Incomplete, 0));
                store.log().unwrap().made_whole().unwrap();
                assert_eq!(open(&disk.after_power_loss(Left::Nothing)).1.history, History::Incomplete, "that was another disk");
            }
            // the mark is gone with the end of the file, and with it the knowledge that there was more
            History::New | History::Whole => {
                seen[if opening.cut.is_some() { 1 } else { 2 }] += 1;
                assert!(len >= HEAD);
                let end = len - opening.cut.map_or(0, |c| c.bytes) as usize;
                let now = disk.bytes(FILE);
                assert!(now[..end] == bytes[..end] && [0, 24].contains(&(now.len() - end)), "what was cut is what was not whole; behind it stands a mark at most");
            }
        }
    }
    assert!(seen.iter().all(|n| *n > 0), "{seen:?}");
}

/// Every bit of a file is turned, one at a time. Nothing is read that was not written, nothing is lost but the record that
/// was hit, and it is always said.
#[test]
fn a_bit_turned_anywhere_costs_its_record_and_is_always_noticed() {
    let (_, bytes, all) = closed();
    let mut lost = [0; 3];
    for bit in 0..bytes.len() * 8 {
        let mut hit = bytes.clone();
        hit[bit / 8] ^= 1 << (bit % 8);
        let disk = Mem::with(&[(FILE, hit.clone())]);
        let (store, opening) = match try_open(&disk) {
            Ok(x) => x,
            Err(e) => panic!("bit {bit}: {e}"),
        };
        let now = known(&store);
        assert!(within(&now, &all), "bit {bit}: something that was not written");
        let missing = all.iter().filter(|(id, v)| now.get(id) != Some(v)).count();
        assert!(missing <= 1, "bit {bit}: {missing} missing");
        let mark = bytes.len() - 24;
        if bit / 8 < mark {
            assert_eq!((opening.history, opening.kept.len()), (History::Incomplete, 1), "bit {bit}");
            assert_eq!(disk.bytes("damaged-0000000000000001"), hit);
            lost[missing] += 1;
        } else {
            assert_eq!((missing, opening.cut), (0, Some(Cut { bytes: 24, records: 0 })), "bit {bit}, in the mark");
            lost[2] += 1;
        }
    }
    assert!(lost.iter().all(|n| *n > 0), "{lost:?}");
}

/// Damage in the middle of a large file: found again behind it, whatever the length field that was hit said.
#[test]
fn what_is_behind_damage_is_read() {
    let disk = Mem::new();
    let (store, _) = open(&disk);
    (0..200).for_each(|i| {
        store.put(text(&format!("item {i}").repeat(40))).unwrap();
    });
    store.log().unwrap().sync().unwrap();
    let mut bytes = disk.bytes(FILE);
    let middle = bytes.len() / 2;
    bytes[middle..middle + 3_000].fill(0xff);
    let (store, opening) = open(&Mem::with(&[(FILE, bytes)]));
    let left = store.read(|l, _| l.live_len());
    assert!((180..200).contains(&left) && opening.history == History::Incomplete, "{left}");
}

/// The mark's place decides, not the damage: the same hole is a crash's before a sync has covered it, and a fault after.
#[test]
fn the_same_hole_is_a_crash_before_a_mark_and_damage_after_one() {
    let disk = Mem::new();
    let (store, _) = open(&disk);
    store.put(text("kept")).unwrap();
    store.log().unwrap().sync().unwrap();
    let hole = disk.bytes(FILE).len();
    store.put(text("lost")).unwrap();
    store.put(text("behind")).unwrap();
    let dig = |mut b: Vec<u8>| {
        b[hole..hole + 8].fill(0);
        Mem::with(&[(FILE, b)])
    };
    let crash = dig(disk.bytes(FILE));
    let (after, opening) = open(&crash);
    assert_eq!((after.read(|l, _| l.live_len()), opening.history), (2, History::Whole), "what is whole behind the hole is taken");
    let cut = opening.cut.unwrap();
    assert_eq!((cut.records, cut.bytes as usize * 2), (1, disk.bytes(FILE).len() - hole));
    assert_eq!((crash.names(), opening.kept.len()), (vec!["log-0000000000000002".to_string()], 0));
    store.log().unwrap().sync().unwrap();
    let (after, opening) = open(&dig(disk.bytes(FILE)));
    assert_eq!((after.read(|l, _| l.live_len()), opening.history), (2, History::Incomplete));
}

/// A mark says what the sync covered, not what was written while it ran.
#[test]
fn a_mark_does_not_speak_for_what_was_written_during_the_sync() {
    let disk = Mem::new();
    let store = Arc::new(open(&disk).0);
    store.put(text("synced")).unwrap();
    let (s, at) = (Arc::clone(&store), Arc::new(Mutex::new(0)));
    let (d, place) = (disk.clone(), Arc::clone(&at));
    disk.hook(move |what| if what.starts_with("sync log") {
        *place.lock().unwrap() = d.bytes(FILE).len();
        s.put(text("during the sync")).unwrap();
    });
    store.log().unwrap().sync().unwrap();
    let mut bytes = disk.bytes(FILE);
    let hole = *at.lock().unwrap();
    bytes[hole..hole + 8].fill(0);
    let (after, opening) = open(&Mem::with(&[(FILE, bytes)]));
    assert_eq!((opening.history, after.read(|l, _| l.live_len())), (History::Whole, 1), "a crash may do that");
    assert_eq!(opening.cut.unwrap().records, 1, "the mark");
}

/// The power goes at every step of taking what a damaged file still holds: its records and the file itself outlive that, and
/// so does the word that the history is incomplete.
#[test]
fn a_power_loss_while_a_damaged_log_is_opened_loses_neither_its_records_nor_the_file() {
    let (_, mut bytes, _) = closed();
    bytes[FIRST + 20] ^= 1;
    let damaged = Mem::with(&[(FILE, bytes.clone())]);
    let whole = damaged.after_a_kill();
    let was = known(&open(&whole).0);
    for stop in 0..whole.asked().len() {
        for left in [Left::Nothing, Left::All].into_iter().chain((0..8).map(Left::Some)) {
            let disk = damaged.after_a_kill();
            disk.plan(move |n, _| if n == stop { Fault::PowerLoss } else { Fault::None });
            let _ = try_open(&disk);
            let after = disk.after_power_loss(left);
            let (store, opening) = open(&after);
            assert_eq!((known(&store), opening.history), (was.clone(), History::Incomplete), "{stop}/{left:?}");
            assert_eq!(after.bytes("damaged-0000000000000001"), bytes, "{stop}/{left:?}");
        }
    }
}

/// In a log that is damaged elsewhere nothing is a crash's tail: the file is kept, and what is whole behind the hole is taken.
#[test]
fn nothing_is_cut_from_a_log_that_is_damaged_elsewhere() {
    let disk = Mem::new();
    let (store, _) = open(&disk);
    store.put(text("one")).unwrap();
    store.log().unwrap().sync().unwrap();
    let hole = disk.bytes(FILE).len();
    store.put(text("hit")).unwrap();
    store.put(text("behind")).unwrap();
    let mut bytes = disk.bytes(FILE);
    bytes[hole..hole + 8].fill(0);
    bytes[0] ^= 1; // the head
    let (store, opening) = open(&Mem::with(&[(FILE, bytes)]));
    assert_eq!((opening.history, opening.cut, opening.kept.len(), store.read(|l, _| l.live_len())), (History::Incomplete, None, 1, 2));
}

/// What an opening found unsynced it syncs before it says so.
#[test]
fn an_opening_syncs_what_it_found_before_it_marks_it() {
    let disk = Mem::new();
    let (store, _) = open(&disk);
    let t = store.put(text("written, not synced")).unwrap();
    let killed = disk.after_a_kill();
    drop(open(&killed));
    let asked = killed.asked();
    let (sync, mark) = (asked.iter().position(|a| a == &format!("sync {FILE}")), asked.iter().position(|a| a == &format!("write {FILE}")));
    assert!(sync.is_some() && sync < mark, "{asked:?}");
    let (store, opening) = open(&killed.after_power_loss(Left::All));
    assert_eq!((known(&store).contains_key(&t.at.id), opening.cut), (true, None));
}

#[test]
fn a_history_made_whole_stays_whole_through_a_rewrite_and_an_opening() {
    for rewrite_first in [false, true] {
        let (_, mut bytes, _) = closed();
        bytes[FIRST + 20] ^= 1;
        let disk = Mem::with(&[(FILE, bytes)]);
        let (store, opening) = open(&disk);
        let log = store.log().unwrap();
        assert_eq!((opening.history, log.is_incomplete()), (History::Incomplete, true));
        log.rewrite().unwrap();
        assert_eq!(open(&disk.after_a_kill()).1.history, History::Incomplete, "a rewrite does not make up for what is missing");
        log.made_whole().unwrap();
        if rewrite_first {
            log.rewrite().unwrap();
        }
        assert_eq!((open(&disk.after_power_loss(Left::Nothing)).1.history, log.is_incomplete()), (History::Whole, false));
        assert!(disk.names().contains(&"damaged-0000000000000001".into()), "the damaged file is not the log's to remove");
    }
}

/// A rewrite that runs while `made_whole` waits for its sync takes the word along.
#[test]
fn a_rewrite_in_the_middle_of_being_made_whole_keeps_that() {
    let (_, mut bytes, _) = closed();
    bytes[FIRST + 20] ^= 1;
    let disk = Mem::with(&[(FILE, bytes)]);
    let store = Arc::new(open(&disk).0);
    let (s, once) = (Arc::clone(&store), std::sync::atomic::AtomicBool::new(false));
    disk.hook(move |what| if what.starts_with("sync log") && !once.swap(true, std::sync::atomic::Ordering::SeqCst) {
        s.log().unwrap().rewrite().unwrap();
    });
    store.log().unwrap().made_whole().unwrap();
    *disk.hook.lock().unwrap() = None;
    assert_eq!((store.log().unwrap().is_incomplete(), open(&disk.after_power_loss(Left::Nothing)).1.history), (false, History::Whole));
}

/// A rename that says it failed may have been done. An opening would then read the new file, so the old one takes nothing more.
#[test]
fn after_a_rename_that_failed_nothing_goes_into_the_old_file() {
    let disk = Mem::new();
    let (store, _) = open(&disk);
    store.put(text("first")).unwrap();
    disk.plan(|_, what| if what.starts_with("rename") { Fault::Fails } else { Fault::None });
    assert!(store.log().unwrap().rewrite().is_err());
    assert!(matches!(store.put(text("second")), Err(StoreError::Log(LogError::Refusing(_)))));
    disk.plan(|_, _| Fault::None);
    store.maintain().unwrap();
    store.put(text("third")).unwrap();
    assert_eq!(known(&open(&disk.after_a_kill()).0), known(&store));
}

/// The log's files are gone and a damaged one is still there: its name is not used again.
#[test]
fn a_file_that_was_kept_is_never_written_over() {
    let kept = "damaged-0000000000000001";
    let disk = Mem::with(&[(kept, b"evidence".to_vec())]);
    drop(open(&disk));
    let log = disk.names().into_iter().find(|n| n.starts_with("log-")).unwrap();
    let mut files = disk.files();
    let node = files.names[&log];
    files.nodes[node].seen[HEAD - 1] ^= 1;
    drop(files);
    assert_eq!(open(&disk).1.kept.len(), 1);
    assert_eq!(disk.bytes(kept), b"evidence");
}

// ── the rewrite ──

#[test]
fn a_rewrite_keeps_what_stands_and_drops_the_rest() {
    let disk = Mem::new();
    let (store, _) = open(&disk);
    let tickets: Vec<Placed> = (0..50).map(|i| store.put(text(&format!("item {i}").repeat(20))).unwrap()).collect();
    for t in &tickets[..40] {
        store.finish(t.at).unwrap();
    }
    let up = store.advance(tickets[45].at, text("up")).unwrap();
    let before = known(&store);
    let did = store.log().unwrap().rewrite().unwrap();
    assert!(did.after * 3 < did.before, "{did:?}");
    assert_eq!((disk.names(), known(&store)), (vec!["log-0000000000000002".to_string()], before.clone()));
    let t = store.put(text("after")).unwrap();
    let (again, opening) = open(&disk.after_a_kill());
    assert_eq!((opening.cut, opening.history, known(&again)), (None, History::Whole, known(&store)));
    assert_eq!(again.read(|l, _| (l.body(up.at).cloned(), l.body(t.at).cloned())), (Some(text("up")), Some(text("after"))));
}

/// The items stand in the file in another order than their ids, and each part of it is read a few times, not once an item.
#[test]
fn a_rewrite_reads_a_file_in_its_own_order() {
    let disk = Mem::new();
    let (store, _) = open(&disk);
    let tickets: Vec<Placed> = (0..600).map(|_| store.put(text(&"x".repeat(10_000))).unwrap()).collect();
    (0..600).for_each(|i| {
        store.advance(tickets[i * 397 % 600].at, text(&"y".repeat(10_000))).unwrap();
    });
    let (len, was) = (store.log().unwrap().bytes().0, disk.read.load(std::sync::atomic::Ordering::SeqCst));
    store.log().unwrap().rewrite().unwrap();
    let read = disk.read.load(std::sync::atomic::Ordering::SeqCst) - was;
    assert!(read < 4 * len, "{read} of {len}");
}

/// What is written while a rewrite copies is in the new file, and an append waits for no more than the last rest.
#[test]
fn appends_go_on_while_a_log_is_rewritten() {
    let disk = Mem::new();
    let store = Arc::new(open(&disk).0);
    (0..50).for_each(|i| {
        store.put(text(&format!("item {i}"))).unwrap();
    });
    let (s, n) = (Arc::clone(&store), std::sync::atomic::AtomicUsize::new(0));
    disk.hook(move |what| {
        // rounds of 2 MB and 500 kB, and then 100 kB, which is little enough
        let nth = if what == "sync new" { n.fetch_add(1, std::sync::atomic::Ordering::SeqCst) } else { 9 };
        if nth < 3 {
            (0..8).for_each(|i| {
                s.put(text(&format!("meanwhile {i}").repeat([20_000, 5_000, 1_000][nth]))).unwrap();
            });
        }
    });
    let did = store.log().unwrap().rewrite().unwrap();
    assert_eq!(store.read(|l, _| l.live_len()), 74);
    assert_eq!(known(&open(&disk.after_power_loss(Left::Nothing)).0), known(&store));
    assert!((1..=256 * 1024).contains(&did.held_up), "{did:?}");
    assert_eq!(disk.asked().iter().filter(|a| *a == "sync new").count(), 5, "the opening, the copy, two rounds, and the rest");
}

/// The power goes at every step of a rewrite, with a change written after its first copy: the log is whole before and after.
#[test]
fn a_power_loss_at_every_step_of_a_rewrite_leaves_one_whole_log() {
    let run = |stop: usize| {
        let disk = Mem::new();
        let store = Arc::new(open(&disk).0);
        let t = store.put(text("synced")).unwrap();
        store.put(text("too")).unwrap();
        store.finish(t.at).unwrap();
        store.log().unwrap().sync().unwrap();
        let (synced, from) = (known(&store), disk.asked().len());
        let (s, once) = (Arc::clone(&store), std::sync::atomic::AtomicBool::new(false));
        disk.hook(move |what| if what == "sync new" && !once.swap(true, std::sync::atomic::Ordering::SeqCst) {
            let _ = s.put(text(&"meanwhile".repeat(200)));
        });
        disk.plan(move |n, _| if n == from + stop { Fault::PowerLoss } else { Fault::None });
        let done = store.log().unwrap().rewrite().is_ok();
        *disk.hook.lock().unwrap() = None;
        let all = known(&store);
        let steps = disk.asked().len() - from;
        (disk, if done { all.clone() } else { synced }, all, steps)
    };
    let steps = run(usize::MAX / 2).3;
    assert!(steps > 6);
    for stop in 0..=steps {
        let (disk, least, most, _) = run(stop);
        for left in [Left::Nothing, Left::All].into_iter().chain((0..40).map(Left::Some)) {
            let after = disk.after_power_loss(left);
            let (store, opening) = open(&after);
            let now = known(&store);
            assert_eq!(opening.history, History::Whole, "{stop}/{left:?}");
            assert!(within(&least, &now) && within(&now, &most), "{stop}/{left:?}");
        }
    }
}

/// Appends that come faster than they can be copied: the rewrite gives up rather than hold them, and nothing has changed.
#[test]
fn a_rewrite_gives_up_on_appends_it_cannot_catch() {
    let disk = Mem::new();
    let store = Arc::new(open(&disk).0);
    store.put(text("first")).unwrap();
    let s = Arc::clone(&store);
    disk.hook(move |what| if what == "sync new" {
        s.put(text(&"x".repeat(9_000_000))).unwrap();
    });
    assert!(matches!(store.log().unwrap().rewrite(), Err(LogError::Busy)));
    *disk.hook.lock().unwrap() = None;
    assert_eq!(disk.names(), [FILE]);
    store.put(text("last")).unwrap();
    assert_eq!(known(&open(&disk.after_a_kill()).0), known(&store));
    assert!(store.log().unwrap().rewrite().is_ok(), "and the next one may");
}

/// A file that was damaged while it is open is not rewritten: the rewrite would make the loss final and silent.
#[test]
fn a_rewrite_that_reads_less_than_was_written_changes_nothing() {
    let disk = Mem::new();
    let (store, _) = open(&disk);
    (0..5).for_each(|i| {
        store.put(text(&format!("item {i}"))).unwrap();
    });
    let whole = disk.bytes(FILE);
    for damage in [FIRST + 30, whole.len() - 1] {
        disk.files().nodes[0].seen[damage] ^= 1;
        assert!(matches!(store.log().unwrap().rewrite(), Err(LogError::Damaged { .. })), "{damage}");
        assert_eq!(disk.names(), [FILE]);
        disk.files().nodes[0].seen[damage] ^= 1;
    }
    // a lost page at its end
    let end = whole.len();
    disk.files().nodes[0].seen[end - 64..].fill(0);
    assert!(store.log().unwrap().rewrite().is_err());
}

#[test]
fn a_store_rewrites_its_log_when_most_of_it_is_dead_and_backs_off_when_that_fails() {
    let disk = Mem::new();
    let (store, _) = open(&disk);
    let big = text(&"x".repeat(1 << 20));
    let tickets: Vec<Placed> = (0..6).map(|_| store.put(big.clone()).unwrap()).collect();
    assert!(store.maintain().unwrap().rewritten.is_none(), "all of it is live");
    tickets[..4].iter().for_each(|t| store.finish(t.at).unwrap());
    disk.plan(|_, what| if what == "create new" { Fault::Fails } else { Fault::None });
    let tried: Vec<bool> = (0..20).map(|_| store.maintain().is_err()).collect();
    let at: Vec<usize> = (0..20).filter(|i| tried[*i]).collect();
    assert_eq!(at, [0, 3, 8, 17], "2, 4 and 8 calls passed over");
    disk.plan(|_, _| Fault::None);
    assert!((0..70).any(|_| store.maintain().unwrap().rewritten.is_some()));
    assert_eq!(store.maintain().unwrap().rewritten, None);
}

// ── two at once, and what outlives a power loss ──

/// Linux tells one of the calls that sync a file of a failed write-back, and the pages count as clean from then on. Two syncs
/// at once: neither may say Ok for what is lost, whichever of the two the kernel tells.
#[test]
fn of_two_syncs_at_once_neither_says_ok_for_what_the_other_was_told_is_lost() {
    for told in 0..2 {
        let disk = Mem::new();
        let store = Arc::new(open(&disk).0);
        (0..5).for_each(|i| {
            store.put(text(&format!("item {i}"))).unwrap();
        });
        let (calls, under_way, most) = (Arc::new(AtomicUsize::new(0)), Arc::new(AtomicUsize::new(0)), Arc::new(AtomicUsize::new(0)));
        let (c, u, m, d) = (Arc::clone(&calls), Arc::clone(&under_way), Arc::clone(&most), disk.clone());
        disk.hook(move |what| if what.starts_with("sync log") {
            m.fetch_max(u.fetch_add(1, SeqCst) + 1, SeqCst);
            std::thread::sleep(std::time::Duration::from_millis(30));
            d.files().nodes.iter_mut().for_each(|n| n.dirty.clear()); // the write-back failed
            u.fetch_sub(1, SeqCst);
        });
        disk.plan(move |_, what| if what.starts_with("sync log") && c.fetch_add(1, SeqCst) == told { Fault::Fails } else { Fault::None });
        let said: Vec<bool> = std::thread::scope(|s| {
            let both: Vec<_> = (0..2).map(|_| s.spawn(|| store.log().unwrap().sync().is_ok())).collect();
            both.into_iter().map(|t| t.join().unwrap()).collect()
        });
        assert_eq!(most.load(SeqCst), 1, "one sync of a file at a time");
        if told == 0 {
            assert_eq!(said, [false, false], "the second would have been told nothing");
            assert!(store.log().unwrap().refusing().is_some());
        }
    }
}

/// The disk's driver panics in a sync. The next caller is not left waiting for ever, and no change is taken: what is on the
/// disk is not known.
#[test]
fn a_sync_that_panics_leaves_no_caller_waiting() {
    let disk = Mem::new();
    let store = Arc::new(open(&disk).0);
    let t = store.put(text("item")).unwrap();
    let n = AtomicUsize::new(0);
    disk.hook(move |what| assert!(!(what.starts_with("sync log") && n.fetch_add(1, SeqCst) == 0), "a planned panic"));
    let s = Arc::clone(&store);
    assert!(std::thread::spawn(move || s.log().unwrap().sync()).join().is_err());
    assert_eq!(store.log().unwrap().refusing(), Some(Refused::Sync));
    let sync = || {
        let (told, tells) = std::sync::mpsc::channel();
        let s = Arc::clone(&store);
        std::thread::spawn(move || told.send(s.log().unwrap().sync().is_ok()));
        tells.recv_timeout(std::time::Duration::from_secs(5))
    };
    assert_eq!(sync(), Ok(false));
    store.maintain().unwrap();
    assert_eq!(store.log().unwrap().refusing(), None);
    store.put(text("after")).unwrap();
    assert_eq!(sync(), Ok(true), "and the rewrite mends it");
    assert!(known(&open(&disk.after_power_loss(Left::Nothing)).0).contains_key(&t.at.id));
}

/// The same in a rewrite: it does not bar the next.
#[test]
fn a_rewrite_that_panics_does_not_bar_the_next() {
    let disk = Mem::new();
    let store = Arc::new(open(&disk).0);
    store.put(text("item")).unwrap();
    let n = AtomicUsize::new(0);
    disk.hook(move |what| assert!(!(what == "create new" && n.fetch_add(1, SeqCst) == 0), "a planned panic"));
    let s = Arc::clone(&store);
    assert!(std::thread::spawn(move || s.log().unwrap().rewrite()).join().is_err());
    assert!(store.log().unwrap().rewrite().is_ok());
}

/// Eight callers ask while a sync is under way and work goes on. One more sync covers what they all asked for, and nobody waits
/// for what was written after it asked.
#[test]
fn callers_that_wait_share_the_next_sync() {
    let disk = Mem::new();
    let store = Arc::new(open(&disk).0);
    store.put(text("first")).unwrap();
    let (syncs, waiting, s) = (Arc::new(AtomicUsize::new(0)), Arc::new(AtomicUsize::new(0)), Arc::downgrade(&store));
    let (n, w) = (Arc::clone(&syncs), Arc::clone(&waiting));
    disk.hook(move |what| if what.starts_with("sync log") {
        // the first sync goes on until all have asked, and each one sees more written while it runs
        if n.fetch_add(1, SeqCst) == 0 {
            while w.load(SeqCst) < 8 {
                std::thread::yield_now();
            }
            std::thread::sleep(std::time::Duration::from_millis(50));
        }
        s.upgrade().unwrap().put(text("more")).unwrap();
    });
    std::thread::scope(|scope| {
        scope.spawn(|| store.log().unwrap().sync().unwrap());
        while syncs.load(SeqCst) == 0 {
            std::thread::yield_now();
        }
        for _ in 0..8 {
            scope.spawn(|| {
                store.put(text("mine")).unwrap();
                waiting.fetch_add(1, SeqCst);
                store.log().unwrap().sync().unwrap();
            });
        }
    });
    assert!(syncs.load(SeqCst) <= 3, "{} syncs for nine callers", syncs.load(SeqCst));
}

/// A store does not ask for a rewrite while one runs.
#[test]
fn a_rewrite_under_way_is_seen() {
    let disk = Mem::new();
    let store = Arc::new(open(&disk).0);
    store.put(text("item")).unwrap();
    disk.plan(|_, what| if what.starts_with("sync log") { Fault::Fails } else { Fault::None });
    assert!(store.log().unwrap().sync().is_err());
    assert!(store.log().unwrap().wants_rewrite(0));
    let (s, seen) = (Arc::downgrade(&store), Arc::new(Mutex::new(Vec::new())));
    let log = Arc::clone(&seen);
    disk.hook(move |what| if what == "create new" {
        log.lock().unwrap().push(s.upgrade().unwrap().log().unwrap().wants_rewrite(0));
    });
    store.log().unwrap().rewrite().unwrap();
    assert_eq!(*seen.lock().unwrap(), [false]);
}

/// Damaged, opened, and damaged again before any rewrite: two files are kept, and the new one takes the place of neither.
#[test]
fn a_second_damage_keeps_a_second_file() {
    let (_, mut first, _) = closed();
    first[FIRST + 20] ^= 1;
    let disk = Mem::with(&[(FILE, first.clone())]);
    drop(open(&disk));
    let mut second = disk.bytes("log-0000000000000002");
    second[HEAD + 20] ^= 1;
    let disk = Mem::with(&[("damaged-0000000000000001", first.clone()), ("log-0000000000000002", second.clone())]);
    let (_, opening) = open(&disk);
    assert_eq!(opening.kept, [PathBuf::from("/log/damaged-0000000000000002")]);
    assert_eq!(disk.names(), ["damaged-0000000000000001", "damaged-0000000000000002", "log-0000000000000003"]);
    assert_eq!((disk.bytes("damaged-0000000000000001"), disk.bytes("damaged-0000000000000002")), (first, second));
}

/// An incomplete history stays incomplete when a crash's hole has the file written anew at the next opening.
#[test]
fn a_hole_in_the_tail_does_not_make_an_incomplete_history_whole() {
    let (_, mut bytes, _) = closed();
    bytes[FIRST + 20] ^= 1;
    let disk = Mem::with(&[(FILE, bytes)]);
    let (store, opening) = open(&disk);
    assert_eq!(opening.history, History::Incomplete);
    let hole = disk.bytes("log-0000000000000002").len();
    store.put(text("lost")).unwrap();
    store.put(text("behind")).unwrap();
    let mut bytes = disk.bytes("log-0000000000000002");
    bytes[hole..hole + 8].fill(0);
    let disk = Mem::with(&[("log-0000000000000002", bytes)]);
    for time in 0..2 {
        let (_, opening) = open(&disk);
        assert_eq!((opening.history, opening.cut.is_some()), (History::Incomplete, time == 0));
    }
    assert_eq!(disk.names(), ["log-0000000000000003"]);
}

/// Nothing is synced after the rewrite or the opening but by them. The power goes, and one bit turns near the start of the
/// file: only its record is gone, and the store knows that.
#[test]
fn a_rewrite_and_an_opening_leave_a_mark_that_outlives_the_power() {
    let bits = |disk: &Mem, name: &str| {
        for at in [200, disk.bytes(name).len() / 2] {
            let mut bytes = disk.bytes(name);
            bytes[at] ^= 0x10;
            let (store, opening) = open(&Mem::with(&[(name, bytes)]));
            assert_eq!((store.read(|l, _| l.live_len()), opening.history), (1_999, History::Incomplete), "{name} at {at}: {:?}", opening.cut);
        }
    };
    let filled = || {
        let disk = Mem::new();
        let (store, _) = open(&disk);
        (0..2_000).for_each(|i| {
            store.put(text(&format!("item number {i}"))).unwrap();
        });
        (disk, store)
    };
    let (disk, store) = filled();
    store.log().unwrap().rewrite().unwrap();
    bits(&disk.after_power_loss(Left::Nothing), "log-0000000000000002");
    let (disk, store) = filled();
    drop(store);
    let again = disk.after_a_kill(); // all of it written, none of it synced
    drop(open(&again));
    bits(&again.after_power_loss(Left::Nothing), FILE);
}

/// The first sync's own mark is lost with the power. A bit that turns then looks like what a crash leaves, and costs its record
/// and no more: what is whole behind it is taken.
#[test]
fn nothing_whole_is_thrown_away_behind_what_looks_like_a_crash() {
    let disk = Mem::new();
    let (store, _) = open(&disk);
    (0..2_000).for_each(|i| {
        store.put(text(&format!("item number {i}"))).unwrap();
    });
    store.log().unwrap().sync().unwrap();
    let left = disk.after_power_loss(Left::Nothing);
    let mut bytes = left.bytes(FILE);
    bytes[200] ^= 0x10;
    let disk = Mem::with(&[(FILE, bytes)]);
    let (store, opening) = open(&disk);
    assert_eq!((store.read(|l, _| l.live_len()), opening.history), (1_999, History::Whole));
    assert!(opening.cut.is_some_and(|c| c.bytes < 200 && c.records == 1_999), "{:?}", opening.cut);
    // and the next opening finds one whole file
    let was = known(&store);
    let (store, opening) = open(&disk.after_power_loss(Left::Nothing));
    assert_eq!((known(&store), opening.cut, opening.kept.len()), (was, None, 0));
}

/// The bytes, the refusal and the history are for an operator's screen: they do not wait for the disk.
#[test]
fn what_a_log_says_of_itself_does_not_wait_for_the_last_part_of_a_rewrite() {
    let disk = Mem::new();
    let store = Arc::new(open(&disk).0);
    store.put(text("item")).unwrap();
    let (s, n, asked) = (Arc::clone(&store), AtomicUsize::new(0), Arc::new(AtomicUsize::new(0)));
    let a = Arc::clone(&asked);
    disk.hook(move |what| if what == "sync new" && n.fetch_add(1, SeqCst) == 1 {
        let (s, a) = (Arc::clone(&s), Arc::clone(&a));
        let look = std::thread::spawn(move || {
            let log = s.log().unwrap();
            let _ = (log.bytes(), log.refusing(), log.is_incomplete());
            a.fetch_add(1, SeqCst);
        });
        let end = std::time::Instant::now() + std::time::Duration::from_millis(500);
        while !look.is_finished() && std::time::Instant::now() < end {
            std::thread::yield_now();
        }
        assert!(look.is_finished(), "it waits for the disk");
    });
    store.log().unwrap().rewrite().unwrap();
    assert_eq!(asked.load(SeqCst), 1);
}

/// A sync that began on the old file and ends after the rewrite: all it was asked for is in the new file, and synced. If the
/// new file's name could not be synced, it is not.
#[test]
fn a_sync_that_ends_after_a_rewrite_says_what_the_new_file_is() {
    for name_fails in [false, true] {
        let disk = Mem::new();
        let store = Arc::new(open(&disk).0);
        let t = store.put(text("item")).unwrap();
        let (s, once) = (Arc::clone(&store), AtomicUsize::new(0));
        disk.hook(move |what| if what.starts_with("sync log") && once.fetch_add(1, SeqCst) == 0 {
            assert_eq!(s.log().unwrap().rewrite().is_err(), name_fails);
        });
        // the old file's sync fails: that no longer matters to anybody
        disk.plan(move |_, what| if what == format!("sync {FILE}") || (name_fails && what == "sync names") { Fault::Fails } else { Fault::None });
        assert_eq!(store.log().unwrap().sync().is_ok(), !name_fails);
        assert_eq!(store.log().unwrap().refusing().is_some(), name_fails);
        *disk.hook.lock().unwrap() = None;
        if !name_fails {
            assert!(known(&open(&disk.after_power_loss(Left::Nothing)).0).contains_key(&t.at.id));
        }
    }
}

/// A new file's number is past every file there, also those that are read past.
#[test]
fn a_new_file_takes_the_place_of_none_that_is_there() {
    let (_, bytes, _) = closed();
    let mut hit = bytes.clone();
    hit[FIRST + 20] ^= 1;
    // the base is damaged, and a file with a higher number is no part of the log: its head names another number
    let names = [(FILE, hit), ("log-0000000000000007", bytes.clone())];
    let disk = Mem::with(&names);
    let (_, opening) = open(&disk);
    assert_eq!((opening.history, opening.kept.len()), (History::Incomplete, 2));
    assert_eq!((disk.names().last().unwrap().as_str(), disk.bytes("damaged-0000000000000007") == bytes), ("log-0000000000000008", true));
}

/// A failed sync that a rewrite mends in the same call is told: the disk is not well.
#[test]
fn maintain_tells_of_a_sync_that_failed_though_it_mended_the_log() {
    let disk = Mem::new();
    let (store, _) = open(&disk);
    store.put(text("item")).unwrap();
    disk.plan(|_, what| if what.starts_with("sync log") { Fault::Fails } else { Fault::None });
    let did = store.maintain().unwrap();
    assert!(did.rewritten.is_some() && matches!(did.sync_failed, Some(LogError::Io { .. })), "{did:?}");
    assert_eq!(store.log().unwrap().refusing(), None);
}

/// Another content of the next hop stands already when an advance is applied: the caller is told, as decided, not only the
/// store that sent it.
#[test]
fn an_advance_whose_content_does_not_stand_says_so() {
    for mine_stands in [false, true] {
        let disk = Mem::new();
        let store = Arc::new(open(&disk).0);
        let t = store.put(text("item")).unwrap();
        let up = t.at.next().unwrap();
        let (low, high) = if text("a").fingerprint() < text("b").fingerprint() { ("a", "b") } else { ("b", "a") };
        let (mine, theirs) = if mine_stands { (high, low) } else { (low, high) };
        let s = Arc::clone(&store);
        MEANWHILE.set(Some(Box::new(move || {
            s.carry(vec![Change::Live { at: up, body: text(theirs) }]).unwrap();
        })));
        let did = store.advance(t.at, text(mine)).unwrap();
        let conflict = did.conflict.expect("two contents met");
        assert_eq!((did.at, conflict.at, conflict.kept, did.ticket.is_some()), (up, up, text(high).fingerprint(), mine_stands));
        assert_eq!(store.read(|l, _| l.body(up).cloned()), Some(text(high)));
    }
}

/// A record without a body is damage, whatever its checksums say: no version writes one.
#[test]
fn a_record_of_no_length_is_damage() {
    let (_, mut bytes, all) = closed();
    let at = bytes.len();
    let owner = [&[7u8; 32][..], &Fingerprint::of(&[b"tuple/orders"]).0, &1u64.to_le_bytes(), &(at as u64).to_le_bytes(), &[0; 8]];
    let seal = super::crc::crc32c(&owner);
    bytes.extend([0; 8]);
    bytes.extend(seal.to_le_bytes());
    bytes.extend([0; 4]);
    let (store, opening) = open(&Mem::with(&[(FILE, bytes)]));
    assert_eq!((known(&store), opening.history, opening.cut.map(|c| c.bytes)), (all, History::Whole, Some(16)));
}

// ── marks, and whose file it is ──

/// While a completion is being written, no other caller is told that it finished the item, and nobody is handed the item.
#[test]
fn an_item_whose_change_is_being_written_is_kept_from_everyone_else() {
    let disk = Mem::new();
    let store = Arc::new(open(&disk).0);
    let t = store.put(text("item")).unwrap();
    let (s, seen) = (Arc::clone(&store), Arc::new(Mutex::new(Vec::new())));
    let log = Arc::clone(&seen);
    disk.hook(move |what| if what.starts_with("write") {
        log.lock().unwrap().push((matches!(s.finish(t.at), Err(StoreError::Busy)), matches!(s.advance(t.at, text("up")), Err(StoreError::Busy)), s.offer(&t.ticket.unwrap(), false)));
    });
    store.finish(t.at).unwrap();
    assert_eq!(*seen.lock().unwrap(), [(true, true, Offer::Keep)]);
    *disk.hook.lock().unwrap() = None;
    assert_eq!(store.offer(&t.ticket.unwrap(), false), Offer::Drop);
    assert!(matches!(store.finish(t.at), Err(StoreError::NotFound)));
    // a refused write leaves the item as it was, free for the next
    let t = store.put(text("another")).unwrap();
    disk.plan(|_, what| if what.starts_with("write") { Fault::Fails } else { Fault::None });
    assert!(store.finish(t.at).is_err());
    assert_eq!((store.offer(&t.ticket.unwrap(), false), store.offer(&t.ticket.unwrap(), true)), (Offer::Take, Offer::Drop));
}

#[test]
fn a_store_says_which_items_are_not_there_and_which_have_gone_on() {
    let (store, opening) = Store::<Text>::open(NODE, None).unwrap();
    assert_eq!((opening.history, store.log().is_none(), store.maintain().unwrap().rewritten.is_none()), (History::New, true, true));
    let t = store.put(text("item")).unwrap();
    let up = store.advance(t.at, text("up")).unwrap();
    assert!(matches!(store.finish(t.at), Err(StoreError::NotFound)));
    assert!(matches!(store.finish(up.at.next().unwrap()), Err(StoreError::NotHere)), "behind the caller");
    let other = ItemRef { id: ItemId::new(Term::for_test(1, None, 1), 0).unwrap(), hop: 0 };
    assert!(matches!(store.finish(other), Err(StoreError::NotHere)));
    assert!(matches!(store.put(Text("x".repeat(LARGEST_BODY + 1))), Err(StoreError::TooLong(_))));
    assert!(matches!(store.advance(up.at, Text("x".repeat(LARGEST_BODY + 1))), Err(StoreError::TooLong(_))));
    // a message from another store: taken, conflicts and refusals told, and its ids never issued here
    let mine = ItemRef { id: ItemId::new(store.read(|_, ids| ids.term()), 9).unwrap(), hop: 0 };
    let now = store.read(|_, ids| ids.term().date_ms());
    let ahead = Run::new(ItemId::new(mine.id.term(), 40).unwrap(), 2, 0).unwrap();
    let taken = store.receive(vec![Change::Live { at: up.at, body: text("zz") }, Change::Live { at: mine, body: text("copy") }, Change::Done(ahead)], now).unwrap();
    assert_eq!((taken.tickets.len(), taken.conflicts.len(), taken.ack), (2, 1, Some(Ack { of: ahead.first().term(), refused: 1 })));
    assert_eq!(store.put(text("next")).unwrap().at.id.counter(), 10);
    // a new term stands above the store's own, though no item of that one is held
    let (empty, _) = Store::<Text>::open(NODE, None).unwrap();
    let mut last = empty.read(|_, ids| ids.term());
    for _ in 0..50 {
        empty.new_term();
        let term = empty.read(|_, ids| ids.term());
        assert!(term > last);
        last = term;
    }
    // a new term stands above every term that is held, also of a store whose clock is ahead
    let ahead_of_us = ItemRef { id: ItemId::new(Term::for_test(now + 60_000, None, 5), 0).unwrap(), hop: 0 };
    store.carry(vec![Change::Live { at: ahead_of_us, body: text("from a fast clock") }]).unwrap();
    store.new_term();
    assert!(store.put(text("later")).unwrap().at.id.term() > ahead_of_us.id.term());
    assert!(matches!(store.receive(vec![Change::Done(ahead), Change::Done(ahead)], now), Err(StoreError::Page(PageError::Order))));
}

/// A store never goes on with a term from its log, so what a crash took from the end of it is never issued again.
#[test]
fn an_opened_store_issues_ids_of_a_new_term() {
    let disk = Mem::new();
    let (store, _) = open(&disk);
    let lost = store.put(text("lost with the power")).unwrap();
    let (store, _) = open(&disk.after_power_loss(Left::Nothing));
    let next = store.put(text("other work")).unwrap();
    assert_ne!(next.at.id, lost.at.id);
    let (again, _) = open(&disk.after_a_kill());
    assert!(again.put(text("more")).unwrap().at.id > lost.at.id);
}

#[test]
fn a_file_of_another_fleet_store_or_version_is_refused_by_name_and_not_changed() {
    let (disk, bytes, _) = closed();
    let open = |c: LogConfig, b: &[u8]| {
        let disk = Mem::with(&[(FILE, b.to_vec())]);
        let e = Log::open_on::<Text>(Arc::new(disk.clone()), &c, None).expect_err("refused");
        assert_eq!((disk.asked().len(), disk.bytes(FILE)), (0, b.to_vec()), "not changed");
        (e.to_string(), e)
    };
    let (said, e) = open(LogConfig { fleet: Some([8; 32]), ..config() }, &bytes);
    assert!(matches!(e, LogError::OtherFleet { .. }) && said.contains(&"07".repeat(32)) && said.contains(&"08".repeat(32)), "{said}");
    let (said, e) = open(LogConfig { fleet: None, ..config() }, &bytes);
    assert!(matches!(e, LogError::OtherFleet { ours: None, .. }) && said.contains("no fleet"), "{said}");
    assert!(matches!(open(LogConfig { store: "tuple/other".into(), ..config() }, &bytes).1, LogError::OtherStore { .. }));
    // a later version's, with this head and with a longer one
    let mut later = bytes.clone();
    later[12] = 2;
    let sum = super::crc::crc32c(&[&later[..HEAD - 4]]).to_le_bytes();
    later[HEAD - 4..HEAD].copy_from_slice(&sum);
    assert!(matches!(open(config(), &later).1, LogError::Newer { format: 2, .. }));
    later[14] = 200;
    assert!(matches!(open(config(), &later).1, LogError::Newer { format: 2, .. }));
    let mut other = bytes.clone();
    other[8..12].copy_from_slice(b"WAL ");
    let sum = super::crc::crc32c(&[&other[..HEAD - 4]]).to_le_bytes();
    other[HEAD - 4..HEAD].copy_from_slice(&sum);
    assert!(matches!(open(config(), &other).1, LogError::NotALog { .. }));
    drop(disk);
}

/// The head is damaged, so nothing says whose file it is. Its records do: another fleet's hold nowhere here.
#[test]
fn records_of_another_fleet_store_file_or_place_are_never_read() {
    let (_, bytes, all) = closed();
    let mut headless = bytes.clone();
    headless[..HEAD].fill(0);
    let read = |c: LogConfig, name: &str, b: &[u8]| Log::open_on::<Text>(Arc::new(Mem::with(&[(name, b.to_vec())])), &c, None).unwrap().ledger.live_len();
    let live = all.values().filter(|v| v.standing != Standing::Done).count();
    assert_eq!(read(config(), FILE, &headless), live, "its own");
    assert_eq!(read(LogConfig { fleet: Some([8; 32]), ..config() }, FILE, &headless), 0);
    assert_eq!(read(LogConfig { store: "tuple/other".into(), ..config() }, FILE, &headless), 0);
    assert_eq!(read(config(), "log-0000000000000009", &bytes), 0, "a file under another number");
    let disk = Mem::with(&[("log-0000000000000009", bytes.clone())]);
    let opening = open(&disk).1;
    assert_eq!((opening.history, opening.cut, disk.bytes("damaged-0000000000000009") == bytes), (History::Incomplete, None, true), "kept, not cut");
    let mut moved = bytes.clone();
    moved.splice(HEAD..HEAD, [0; 8]);
    assert_eq!(read(config(), FILE, &moved), 0, "records eight bytes on");
}

/// A record that is whole and that this version does not know is no damage: nothing is changed.
#[test]
fn a_whole_record_of_an_unknown_kind_or_content_refuses_the_open() {
    #[derive(Clone, Debug)]
    struct Other;
    impl Body for Other {
        fn fingerprint(&self) -> Fingerprint { Fingerprint([1; 16]) }
        fn size(&self) -> usize { 0 }
    }
    impl Stored for Other {
        fn encode(&self, _: &mut Vec<u8>) -> Result<(), TooLong> { Ok(()) }
        fn decode(_: &[u8], _: Fingerprint) -> Option<Self> { None }
    }
    let (disk, _, _) = closed();
    let disk = disk.after_a_kill();
    let e = Log::open_on::<Other>(Arc::new(disk.clone()), &config(), None).unwrap_err();
    assert!(matches!(e, LogError::Unreadable { at: 136, .. }) && disk.asked().is_empty(), "{e}");
}

/// The format allows a log of several files: a base, and later ones that go on from it.
#[test]
fn a_log_of_several_files_is_read_from_its_newest_base_on() {
    // one store's log, rewritten once, gives a file 2 that is a base; file 1 is what was there before
    let disk = Mem::new();
    let (store, _) = open(&disk);
    let t = store.put(text("one")).unwrap();
    store.log().unwrap().sync().unwrap();
    let one = disk.bytes(FILE);
    store.finish(t.at).unwrap();
    store.log().unwrap().rewrite().unwrap();
    let u = store.put(text("two")).unwrap();
    store.log().unwrap().sync().unwrap();
    let two = disk.bytes("log-0000000000000002");
    let not_a_base = |mut b: Vec<u8>| {
        b[16] = 0;
        let sum = super::crc::crc32c(&[&b[..HEAD - 4]]).to_le_bytes();
        b[HEAD - 4..HEAD].copy_from_slice(&sum);
        b
    };
    let both = |a: &Vec<u8>, b: Vec<u8>| Mem::with(&[(FILE, a.clone()), ("log-0000000000000002", b)]);
    // a rewrite's old file, left by a crash: read past, and removed
    let d = both(&one, two.clone());
    let (s, o) = open(&d);
    assert_eq!((known(&s), o.history, d.names().len()), (known(&store), History::Whole, 1));
    // a second file that goes on from the first: both are read, and both stay
    let d = both(&one, not_a_base(two.clone()));
    let (s, o) = open(&d);
    assert_eq!((known(&s), o.history, d.names().len()), (known(&store), History::Whole, 2));
    s.put(text("three")).unwrap();
    s.log().unwrap().rewrite().unwrap();
    let (s, _) = open(&d.after_a_kill());
    assert_eq!((s.read(|l, _| l.live_len()), d.after_a_kill().names().len() - 1), (2, 1), "one base; the first file goes at the next opening");
    // a missing base, and a hole in the numbers, are damage
    assert_eq!(open(&Mem::with(&[("log-0000000000000002", not_a_base(two.clone()))])).1.history, History::Incomplete);
    let mut third = not_a_base(two.clone())[..HEAD].to_vec();
    third[24] = 3;
    let third = not_a_base(third);
    assert_eq!(open(&Mem::with(&[(FILE, one.clone()), ("log-0000000000000002", not_a_base(two.clone())), ("log-0000000000000003", third.clone())])).1.history, History::Whole);
    assert_eq!(open(&Mem::with(&[(FILE, one.clone()), ("log-0000000000000003", third)])).1.history, History::Incomplete, "the second is missing");
    // a damaged base: what the file before it still says is taken too
    let mut hit = two.clone();
    hit[HEAD + 20] ^= 1; // a rewritten file has its mark behind what it was made with
    let d = both(&one, hit);
    let (s, o) = open(&d);
    assert_eq!((o.history, o.kept.len(), known(&s).contains_key(&t.at.id), known(&s).contains_key(&u.at.id)), (History::Incomplete, 2, true, true));
}

// ── on a real disk ──

fn dir(name: &str) -> PathBuf {
    let d = std::env::temp_dir().join(format!("mycelium-item-log-{name}-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&d);
    d
}

#[test]
fn a_log_on_a_real_disk_is_opened_by_one_store_at_a_time() {
    let d = dir("real");
    let c = LogConfig::new(d.join("deep/orders"), "tuple/orders");
    let (store, opening) = Store::<Text>::open(NODE, Some(&c)).unwrap();
    assert_eq!(opening.history, History::New);
    let t = store.put(text("one")).unwrap();
    store.finish(store.put(text("two")).unwrap().at).unwrap();
    assert!(matches!(Store::<Text>::open(NODE, Some(&c)), Err(LogError::InUse { .. })), "in one process");
    store.maintain().unwrap();
    store.log().unwrap().rewrite().unwrap();
    store.put(text("three")).unwrap();
    let was = known(&store);
    drop(store);
    let (store, opening) = Store::<Text>::open(NODE, Some(&c)).unwrap();
    assert_eq!((known(&store), opening.history, opening.cut), (was, History::Whole, None));
    assert_eq!(store.read(|l, _| l.body(t.at).cloned()), Some(text("one")));
    std::fs::remove_dir_all(&d).unwrap();
}

/// A 2.x log is one file where this one is a directory.
#[test]
fn a_log_of_2_x_is_refused_by_name_with_what_to_do() {
    let d = dir("2x");
    std::fs::create_dir_all(&d).unwrap();
    for (magic, says) in [(&b"MTSWAL\x02\x00rest"[..], Some("tuple-space")), (b"MBBWAL\x01\x00", Some("blackboard")), (b"MTS", None), (b"something else", None)] {
        let file = d.join("tuple.wal");
        std::fs::write(&file, magic).unwrap();
        let e = Store::<Text>::open(NODE, Some(&LogConfig::new(&file, "tuple/orders"))).err().unwrap();
        match says {
            Some(of) => assert!(matches!(&e, LogError::From2x { of: o, .. } if *o == of) && e.to_string().contains("move the file aside"), "{e}"),
            None => assert!(matches!(e, LogError::NotALog { .. }), "{e}"),
        }
        assert_eq!(std::fs::read(&file).unwrap(), magic, "not changed");
        assert_eq!(std::fs::read_dir(&d).unwrap().count(), 1, "nothing was made beside it");
    }
    std::fs::remove_dir_all(&d).unwrap();
}

/// Four writers, one syncing and rewriting: what every caller was told is there afterwards.
#[test]
fn writers_syncs_and_rewrites_at_once() {
    let d = dir("threads");
    let c = LogConfig::new(&d, "tuple/orders");
    let (store, _) = Store::<Text>::open(NODE, Some(&c)).unwrap();
    let stop = std::sync::atomic::AtomicBool::new(false);
    let rewrites = std::thread::scope(|s| {
        let writers: Vec<_> = (0..4).map(|w| {
            let store = &store;
            s.spawn(move || for i in 0..400 {
                let t = store.put(text(&format!("{w}/{i}").repeat(50))).unwrap();
                match i % 3 {
                    0 => store.finish(t.at).unwrap(),
                    1 => {
                        store.advance(t.at, text("up")).unwrap();
                    }
                    _ => {}
                }
            })
        }).collect();
        let keeper = s.spawn(|| {
            let mut n = 0;
            while !stop.load(std::sync::atomic::Ordering::SeqCst) {
                store.log().unwrap().sync().unwrap();
                n += usize::from(store.log().unwrap().rewrite().is_ok());
            }
            n
        });
        writers.into_iter().for_each(|w| w.join().unwrap());
        stop.store(true, std::sync::atomic::Ordering::SeqCst);
        keeper.join().unwrap()
    });
    let was = known(&store);
    drop(store);
    assert!(rewrites > 0 && was.len() == 1_600);
    assert_eq!(known(&Store::<Text>::open(NODE, Some(&c)).unwrap().0), was);
    std::fs::remove_dir_all(&d).unwrap();
}

/// A length that does not fit 32 bits is an error where it is written, and one that does not hold is none where it is read.
#[test]
fn a_length_is_never_cut_to_fit() {
    let mut out = Vec::new();
    put_part(&mut out, &[7; 70_000]).unwrap();
    put_part(&mut out, b"").unwrap();
    let mut rest = &out[..];
    assert_eq!((take_part(&mut rest).map(<[u8]>::len), take_part(&mut rest), take_part(&mut rest)), (Some(70_000), Some(&b""[..]), None));
    let mut short = &out[..69_000];
    assert_eq!(take_part(&mut short), None);
    let mut huge = &[0xff, 0xff, 0xff, 0xff, 1][..];
    assert_eq!(take_part(&mut huge), None);
    assert_eq!(TooLong { bytes: 5, most: 4 }.to_string(), "5 bytes where at most 4 fit");
}
