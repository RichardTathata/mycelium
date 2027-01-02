//! Live visual showcase of the community-microgrid blackboard — a browser dashboard.
//!
//! Companion to the batch `microgrid` example: same domain (a neighbourhood energy
//! co-op sharing ONE fact pool, no dispatcher), but it runs **forever** and serves a
//! live animated canvas so you can *watch* the blackboard's defining split happen:
//!
//! - **Reading is unconditional + concurrent (`rd`)** — a `forecaster` and a `tariff`
//!   agent both observe the whole surplus pool non-destructively, every tick. Their
//!   "sees N" counters track the shared, concurrent view.
//! - **Consuming a finite fact is competitive + exactly-once (`in`)** — two storage
//!   executors (`community-battery`, `ev-charger`) race to `claim` + `ack` each surplus.
//!   Exactly one charges against it; the dashboard asserts no fact is claimed twice and
//!   shows a green "exactly-once" badge (red if ever violated).
//!
//! An inverter posts a new `surplus` fact (feeder 4, varying kWh) a few times a second,
//! gossiped to all. Posting rate and drain rate fluctuate, so a visible pool builds up
//! and drains — the glowing dots on the feeder bus.
//!
//! Run:
//!   cargo run -p mycelium-blackboard --example microgrid_viz --features gateway,metrics
//!
//! Then open http://127.0.0.1:8091/ — no external dependencies, works offline. Ctrl-C to exit.
//!
//! Record a run for the documentation site instead of serving one:
//!   cargo run -p mycelium-blackboard --example microgrid_viz -- --record docs/examples/traces/microgrid.jsonl --ticks 120
//!
//! The recorder runs the same agents on one board for `--ticks` ticks, with a fixed seed, fixed rates and
//! simulated time, and writes each `/state` snapshot as one JSON line with a rising `t` (ms). The same
//! command records the same sequence of posts, reads, claims and acks; the fact ids differ from run to run,
//! because the board makes them from its clock and a random part. It marks the moments the example page
//! walks through with `"step": k` (see [`STEP_NOTES`]), serves nothing, and exits 0 only if every check in
//! [`RecCheck`] held; on a failure it leaves no trace at the path, so nothing can play a failed run.
//! The canvas renderer the dashboard loads is `docs/assets/viz/microgrid.js`, shared with the docs
//! site's flow player.

use std::collections::{BTreeMap, HashSet, VecDeque};
use std::io::Write as _;
use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex};
use std::time::Duration;

use bytes::Bytes;
use mycelium::{GossipAgent, GossipConfig, NodeId};
use mycelium_blackboard::{Blackboard, BoardConfig, BoardRole, ClaimId, Claimed, Predicate};
use tokio::io::{AsyncReadExt, AsyncWriteExt};
use tokio::net::TcpListener;
use tokio::{signal, time};

const HTTP_PORT: u16 = 8091;
/// The mycelium gateway (for the Ops Console) — served only when built `--features gateway`
/// (this companion crate has default-features off). `/stats` · `/gateway/fleet` · `/gateway/diagnose`.
const OPS_PORT: u16 = 9091;
/// The Mycelium concepts + services this demo exercises — injected into the dashboard's "what you're
/// seeing" box (the UI-example contract; see docs/wiki/dev/ui-example-contract.md). `tag` is a
/// layer/service key the shared panel colour-codes (I·II·III·IV · companion · gateway · audit).
const CONCEPTS: &str = r#"[
  {"tag":"I","name":"gossip-KV","gloss":"the blackboard is KV entries — LWW · HLC"},
  {"tag":"companion","name":"blackboard","gloss":"rd/in non-destructive reads + competitive exactly-once claims"},
  {"tag":"IV","name":"capabilities","gloss":"depots advertise; work resolves by need, no dispatcher"},
  {"tag":"gateway","name":"gateway + metrics","gloss":"/stats · /gateway/fleet · /metrics — this Ops Console"}
]"#;
const RENDER_MS: u64 = 500;
const POST_BASE_MS: u64 = 800;
const READ_MS: u64 = 600;
const POOL_CAP: usize = 40;
const RECENT_CAP: usize = 8;
/// The canvas renderer, shared with the docs site's flow player (`docs/assets/flow-player.js`).
const RENDERER_JS: &str = include_str!("../../docs/assets/viz/microgrid.js");

// ── Record mode: fixed seed, fixed rates, simulated time ───────────────
const REC_SEED: u64 = 0x1234_5678_9abc_def0;
/// Simulated milliseconds per tick; each tick writes three snapshots (read · claim · post).
const REC_TICK_MS: u64 = 600;
const REC_PHASE_MS: u64 = 200;
/// The fewest ticks the recorder accepts. With the fixed rates, about 30 ticks are needed before the pool
/// drains and step 5 can be marked; 60 leaves a margin, so a small change to the rates does not lose step 5.
const REC_MIN_TICKS: u64 = 60;
/// The most: a bound on the run's length, and on `t`, well inside `u64`.
const REC_MAX_TICKS: u64 = 100_000;
/// The trace's header line names this format and version (`docs/examples/traces/FORMAT.md`).
const TRACE_FORMAT: &str = "mycelium-flow-trace";
const TRACE_VERSION: u32 = 1;
/// The walkthrough steps the recorder marks, in order: `"step": k` carries `STEP_NOTES[k - 1]`.
const STEP_NOTES: [&str; 5] = [
    "the inverter posts the first surplus fact",
    "forecaster and tariff read the same pool, and reading removes nothing",
    "both storage executors claim at once; each fact goes to exactly one",
    "the first claim is acked: that surplus is consumed, once",
    "posting has stopped and the pool is drained; every fact was consumed exactly once",
];

// ── Shared dashboard snapshot served to the browser ────────────────────
#[derive(Default)]
struct VizState {
    generation: u64,
    posted_total: u64,
    available: usize,
    pool: Vec<(u64, f64)>, // (id, kwh) of currently-claimable facts
    battery_claimed: u64,
    charger_claimed: u64,
    forecaster_sees: usize,
    tariff_sees: usize,
    recent: VecDeque<(u64, f64, String)>, // last claims: (id, kwh, by)
    holding: Vec<(u64, f64, String)>,     // claimed, not yet acked: (id, kwh, by); the recorder fills it
    exactly_once_ok: bool,
}

impl VizState {
    fn to_json(&self) -> String {
        self.json_with("")
    }

    /// The `/state` object, with `prefix` (`"k":v,` pairs, or empty) as its first fields.
    fn json_with(&self, prefix: &str) -> String {
        let pool_str: Vec<String> = self
            .pool
            .iter()
            .take(POOL_CAP)
            .map(|(id, kwh)| format!(r#"{{"id":{id},"kwh":{kwh:.2}}}"#))
            .collect();
        let recent_str: Vec<String> = self
            .recent
            .iter()
            .map(|(id, kwh, by)| format!(r#"{{"id":{id},"kwh":{kwh:.2},"by":"{by}"}}"#))
            .collect();
        let holding_str: Vec<String> = self
            .holding
            .iter()
            .map(|(id, kwh, by)| format!(r#"{{"id":{id},"kwh":{kwh:.2},"by":"{by}"}}"#))
            .collect();
        format!(
            r#"{{{}"generation":{},"posted_total":{},"available":{},"pool":[{}],"battery_claimed":{},"charger_claimed":{},"forecaster_sees":{},"tariff_sees":{},"recent":[{}],"holding":[{}],"exactly_once_ok":{}}}"#,
            prefix,
            self.generation,
            self.posted_total,
            self.available,
            pool_str.join(","),
            self.battery_claimed,
            self.charger_claimed,
            self.forecaster_sees,
            self.tariff_sees,
            recent_str.join(","),
            holding_str.join(","),
            self.exactly_once_ok,
        )
    }
}

// ── Minimal HTTP server — no dependencies beyond tokio ────────────────
// Serves the HTML dashboard at / and the JSON state at /state, same origin
// so there are no CORS or file:// restrictions. Mirrors examples/conway.rs.
async fn serve_http(state: Arc<Mutex<VizState>>) {
    let listener = match TcpListener::bind(format!("127.0.0.1:{HTTP_PORT}")).await {
        Ok(l) => l,
        Err(e) => {
            eprintln!("HTTP server failed to bind :{HTTP_PORT} — {e}");
            return;
        }
    };
    eprintln!("╔══════════════════════════════════════════════════╗");
    eprintln!("║  Microgrid blackboard — live dashboard           ║");
    eprintln!("║  Open in browser → http://127.0.0.1:{HTTP_PORT}/      ║");
    eprintln!("╚══════════════════════════════════════════════════╝");

    loop {
        let Ok((mut stream, _)) = listener.accept().await else {
            continue;
        };
        let st = state.clone();
        tokio::spawn(async move {
            let mut buf = [0u8; 512];
            let n = stream.read(&mut buf).await.unwrap_or(0);
            let req = std::str::from_utf8(&buf[..n]).unwrap_or("");

            if req.starts_with("OPTIONS") {
                let _ = stream
                    .write_all(
                        b"HTTP/1.1 204 No Content\r\n\
                          Access-Control-Allow-Origin: *\r\n\
                          Connection: close\r\n\r\n",
                    )
                    .await;
                return;
            }

            if req.contains("GET /state") {
                let json = match st.lock() {
                    Ok(g) => g.to_json(),
                    Err(_) => return,
                };
                let response = format!(
                    "HTTP/1.1 200 OK\r\n\
                     Content-Type: application/json\r\n\
                     Access-Control-Allow-Origin: *\r\n\
                     Content-Length: {}\r\n\
                     Connection: close\r\n\r\n{}",
                    json.len(),
                    json
                );
                let _ = stream.write_all(response.as_bytes()).await;
            } else if req.contains("GET /microgrid.js") {
                let response = format!(
                    "HTTP/1.1 200 OK\r\n\
                     Content-Type: text/javascript; charset=utf-8\r\n\
                     Content-Length: {}\r\n\
                     Connection: close\r\n\r\n{}",
                    RENDERER_JS.len(),
                    RENDERER_JS
                );
                let _ = stream.write_all(response.as_bytes()).await;
            } else {
                // Inject the "⚙ Ops Console" back-link, pre-targeted at this node's gateway.
                // Empty (button hidden) unless built `--features gateway`, since the console
                // reads this node through that gateway.
                let console_link = if cfg!(feature = "gateway") {
                    format!(
                        "<a class=\"opsbtn\" href=\"http://127.0.0.1:8099/?target=127.0.0.1:{OPS_PORT}\" \
                         title=\"Open this cluster in the Mycelium Ops Console\">⚙ Ops Console</a>"
                    )
                } else {
                    String::new()
                };
                let html = include_str!("microgrid_viz.html")
                    .replace("__OPS_CONSOLE_LINK__", &console_link)
                    .replace("__CONCEPTS__", CONCEPTS);
                let response = format!(
                    "HTTP/1.1 200 OK\r\n\
                     Content-Type: text/html; charset=utf-8\r\n\
                     Content-Length: {}\r\n\
                     Connection: close\r\n\r\n{}",
                    html.len(),
                    html
                );
                let _ = stream.write_all(response.as_bytes()).await;
            }
        });
    }
}

/// A fact's number on the page: one board serves here from start to end, and its ids count up.
fn num(id: mycelium_blackboard::ItemId) -> u64 {
    u64::from(id.counter())
}

// ── Tiny deterministic PRNG (xorshift64*) — keeps the demo dependency-free ──
fn next_rand(state: &mut u64) -> u64 {
    let mut x = *state;
    x ^= x >> 12;
    x ^= x << 25;
    x ^= x >> 27;
    *state = x;
    x.wrapping_mul(0x2545_F491_4F6C_DD1D)
}
// Uniform-ish f64 in [lo, hi).
fn rand_range(state: &mut u64, lo: f64, hi: f64) -> f64 {
    let r = (next_rand(state) >> 11) as f64 / (1u64 << 53) as f64;
    lo + r * (hi - lo)
}

fn kwh_of(fact_attrs: &BTreeMap<String, String>) -> f64 {
    fact_attrs
        .get("kwh")
        .and_then(|s| s.parse::<f64>().ok())
        .unwrap_or(0.0)
}

enum Mode {
    Live,
    Record { path: PathBuf, ticks: u64 },
}

/// `--record <path> --ticks <n>` records; anything else runs the live dashboard, which ignores arguments it does
/// not know, as it always has.
fn parse_args(args: impl IntoIterator<Item = String>) -> Result<Mode, String> {
    const USAGE: &str = "usage: microgrid_viz [--record <path> --ticks <n>]";
    let mut args = args.into_iter();
    let (mut path, mut ticks, mut unknown) = (None, None, Vec::new());
    while let Some(arg) = args.next() {
        match arg.as_str() {
            "--record" => path = Some(PathBuf::from(args.next().ok_or("--record needs a path")?)),
            "--ticks" => {
                let n = args.next().ok_or("--ticks needs a number")?;
                ticks = Some(n.parse::<u64>().map_err(|e| format!("--ticks {n:?}: {e}"))?);
            }
            other => unknown.push(other.to_string()),
        }
    }
    match (path, ticks) {
        (None, None) => Ok(Mode::Live),
        _ if !unknown.is_empty() => Err(format!("unknown argument {:?} with --record; {USAGE}", unknown[0])),
        (Some(path), Some(ticks)) if (REC_MIN_TICKS..=REC_MAX_TICKS).contains(&ticks) => Ok(Mode::Record { path, ticks }),
        (Some(_), Some(_)) => Err(format!("--ticks must be from {REC_MIN_TICKS} to {REC_MAX_TICKS}")),
        _ => Err(format!("--record and --ticks go together; {USAGE}")),
    }
}

#[tokio::main]
async fn main() -> Result<(), Box<dyn std::error::Error>> {
    if let Mode::Record { path, ticks } = parse_args(std::env::args().skip(1))? {
        return write_atomically(&path, |tmp| record(tmp, ticks)).await;
    }
    // ── One agent, one shared blackboard: the whole co-op reasons over it. ──
    let port = mycelium::test_util::alloc_port();
    let agent = Arc::new(GossipAgent::new(
        NodeId::new("127.0.0.1", port)?,
        {
            let mut cfg = GossipConfig::default();
            cfg.bind_port = port;
            cfg.http_port = Some(OPS_PORT);
            // The Ops Console page, served on :8099, reads this gateway from the browser (Y3).
            cfg.gateway_cors_origins = vec!["http://127.0.0.1:8099".into()];
            // Always name the cluster (never null on /stats); overridable via GOSSIP_CLUSTER_NAME.
            cfg.cluster_name = Some(std::env::var("GOSSIP_CLUSTER_NAME").unwrap_or_else(|_| "microgrid".to_string()));
            cfg
        },
    ));
    agent.start().await?;
    #[cfg(feature = "gateway")]
    {
        // Self-advertise this node's browser UI so the Ops Console can offer a live
        // "↗ visualiser" click-through (the `ui/viz` + `ui/label` KV convention — any
        // gateway node with a UI opts in with these two writes). The reverse link (the
        // "⚙ Ops Console" button on the dashboard) is injected into the HTML below.
        let _ = agent.kv().set("ui/viz", format!("http://127.0.0.1:{HTTP_PORT}/"));
        let _ = agent.kv().set("ui/label", "Microgrid balancing".to_string());
        eprintln!("║  Ops Console     → http://127.0.0.1:{OPS_PORT}/      ║");
    }
    let bb = Blackboard::new(
        Arc::clone(&agent),
        { let mut board = BoardConfig::default(); board.namespace = Arc::from("microgrid"); board.role = BoardRole::Primary; board },
    )
    .await?;

    let state = Arc::new(Mutex::new(VizState { exactly_once_ok: true, ..Default::default() }));
    // Every id ever claimed — the exactly-once invariant is "no id appears twice".
    let claimed_ids: Arc<Mutex<HashSet<u64>>> = Arc::new(Mutex::new(HashSet::new()));

    // ── HTTP dashboard — start first so the browser can connect immediately. ──
    {
        let st = state.clone();
        tokio::spawn(async move { serve_http(st).await });
    }
    eprintln!("microgrid: blackboard primary on 127.0.0.1:{port} · dashboard :{HTTP_PORT}");

    let surplus = Predicate::new().eq("kind", "surplus");

    // ── Inverter: posts a fresh surplus fact onto feeder 4 a few times a second. ──
    // Cycles between a BURST phase (posts faster than the two executors drain, so a
    // visible pool builds up) and a LULL phase (posts slowly, letting them catch up).
    {
        let (bb, st) = (Arc::clone(&bb), state.clone());
        tokio::spawn(async move {
            let mut rng = 0x1234_5678_9abc_def0u64;
            let mut phase_ticks = 0u32;
            let mut bursting = true;
            loop {
                let kwh = rand_range(&mut rng, 1.0, 5.0);
                let attrs = BTreeMap::from([
                    ("kind".to_string(), "surplus".to_string()),
                    ("feeder".to_string(), "4".to_string()),
                    ("kwh".to_string(), format!("{kwh:.1}")),
                ]);
                if bb.post(attrs, Bytes::from(format!("surplus-{kwh:.1}kwh"))).await.is_ok()
                    && let Ok(mut g) = st.lock()
                {
                    g.posted_total += 1;
                }
                // ~14 posts per phase, then flip. Burst outruns the drain; lull trails it.
                phase_ticks += 1;
                if phase_ticks >= 14 {
                    phase_ticks = 0;
                    bursting = !bursting;
                }
                let base = if bursting { 250.0 } else { POST_BASE_MS as f64 * 1.6 };
                let ms = (base + rand_range(&mut rng, -120.0, 120.0)).max(120.0) as u64;
                time::sleep(Duration::from_millis(ms)).await;
            }
        });
    }

    // ── Readers: forecaster + tariff both `rd` the pool (non-destructive, concurrent). ──
    for name in ["forecaster", "tariff"] {
        let (bb, st, pred) = (Arc::clone(&bb), state.clone(), surplus.clone());
        tokio::spawn(async move {
            let mut ticker = time::interval(Duration::from_millis(READ_MS));
            loop {
                ticker.tick().await;
                if let Ok(facts) = bb.read(&pred).await
                    && let Ok(mut g) = st.lock()
                {
                    match name {
                        "forecaster" => g.forecaster_sees = facts.len(),
                        _ => g.tariff_sees = facts.len(),
                    }
                }
            }
        });
    }

    // ── Executors: community-battery + ev-charger compete to `claim` + `ack` (exactly-once). ──
    for name in ["community-battery", "ev-charger"] {
        let (bb, st, ids, pred) = (Arc::clone(&bb), state.clone(), Arc::clone(&claimed_ids), surplus.clone());
        tokio::spawn(async move {
            let mut rng = name.bytes().fold(0xf00d_babe_u64, |a, b| a.wrapping_mul(31).wrapping_add(b as u64)) | 1;
            loop {
                match bb.claim(&pred).await {
                    Ok(Some(Claimed { claim, fact })) => {
                        let kwh = kwh_of(&fact.attributes);
                        // Exactly-once check: an id we've seen before is a violation.
                        let first_time = ids.lock().map(|mut s| s.insert(num(fact.id))).unwrap_or(true);
                        // ... charge the battery / EV against this finite surplus ...
                        let _ = bb.ack(claim).await;
                        if let Ok(mut g) = st.lock() {
                            if !first_time {
                                g.exactly_once_ok = false;
                            }
                            match name {
                                "community-battery" => g.battery_claimed += 1,
                                _ => g.charger_claimed += 1,
                            }
                            g.recent.push_front((num(fact.id), kwh, name.to_string()));
                            g.recent.truncate(RECENT_CAP);
                        }
                        // Charging takes a moment — lets the pool breathe.
                        let ms = rand_range(&mut rng, 250.0, 900.0) as u64;
                        time::sleep(Duration::from_millis(ms)).await;
                    }
                    // Pool empty right now — wait for the inverter to post more.
                    Ok(None) => time::sleep(Duration::from_millis(180)).await,
                    // Transient error — back off, keep the executor alive.
                    Err(_) => time::sleep(Duration::from_millis(300)).await,
                }
            }
        });
    }

    // ── Render loop: snapshot the live pool for the dashboard every RENDER_MS. ──
    let mut ticker = time::interval(Duration::from_millis(RENDER_MS));
    loop {
        tokio::select! {
            _ = ticker.tick() => {
                // Non-destructive read of the currently-claimable pool.
                let pool: Vec<(u64, f64)> = bb
                    .read(&surplus)
                    .await
                    .map(|facts| facts.iter().map(|f| (num(f.id), kwh_of(&f.attributes))).collect())
                    .unwrap_or_default();
                if let Ok(mut g) = state.lock() {
                    g.generation += 1;
                    g.available = pool.len();
                    g.pool = pool;
                }
            }
            _ = signal::ctrl_c() => break,
        }
    }

    eprintln!("\nShutting down…");
    bb.shutdown().await;
    agent.shutdown().await;
    Ok(())
}

/// One storage executor in the recorder: the claim it holds and the tick it acks it on.
struct RecExecutor {
    name: &'static str,
    holding: Option<(ClaimId, f64, u64)>, // (id, kwh, ack on tick)
    rng: u64,
}

/// The inverter stops posting at 3/5 of the run, so the rest of it shows the pool drain.
fn rec_post_until(ticks: u64) -> u64 {
    ticks * 3 / 5
}

/// Facts the inverter posts on `tick`: one to start, then cycles of 16 ticks, a burst of 2 per tick
/// for 8 (faster than the two executors drain) and a lull of 1 every 4th tick for 8.
fn rec_posts_for(tick: u64) -> u32 {
    let c = tick % 16;
    match (tick, c) {
        (0, _) => 1,
        (_, 0..=7) => 2,
        (_, _) => u32::from(c.is_multiple_of(4)),
    }
}

/// What the recorded run must show, checked as it happens; the page claims each of these. Pure, so the tests
/// below can feed it a run that goes wrong.
#[derive(Default)]
struct RecCheck {
    marked: [bool; 5],
    /// Every id ever handed out by a claim.
    claimed: HashSet<u64>,
    /// Claimed and not yet acked.
    held: HashSet<u64>,
    acked: u64,
    posted: u64,
}

impl RecCheck {
    /// Mark walkthrough step `k` if it is not marked yet; true when it is newly marked. A step before an
    /// unmarked earlier one is an error.
    fn mark(&mut self, tick: u64, k: usize) -> Result<bool, String> {
        if self.marked[k - 1] {
            return Ok(false);
        }
        if let Some(j) = self.marked[..k - 1].iter().position(|m| !m) {
            return Err(format!("tick {tick}: step {k} reached before step {}", j + 1));
        }
        self.marked[k - 1] = true;
        Ok(true)
    }

    fn post(&mut self) {
        self.posted += 1;
    }

    /// A snapshot of the readable pool: the two readers saw all of it (reading removed nothing), and no fact
    /// an executor holds is in it (a claimed fact leaves the readable pool at once).
    fn read(&self, tick: u64, readers: Option<(usize, usize)>, pool: &[u64]) -> Result<(), String> {
        if let Some((f, t)) = readers
            && (f != pool.len() || t != pool.len())
        {
            return Err(format!("tick {tick}: a read changed the pool (forecaster {f}, tariff {t}, pool {})", pool.len()));
        }
        if let Some(id) = pool.iter().find(|id| self.held.contains(id)) {
            return Err(format!("tick {tick}: fact {id} is claimed but still readable"));
        }
        Ok(())
    }

    /// A claim handed out `id`: no fact may be handed out twice.
    fn claim(&mut self, tick: u64, id: u64) -> Result<(), String> {
        if !self.claimed.insert(id) {
            return Err(format!("tick {tick}: fact {id} was claimed twice"));
        }
        self.held.insert(id);
        Ok(())
    }

    /// An ack consumed `id`: only a held fact, and only once.
    fn ack(&mut self, tick: u64, id: u64) -> Result<(), String> {
        if !self.held.remove(&id) {
            return Err(format!("tick {tick}: fact {id} was acked without being held"));
        }
        self.acked += 1;
        Ok(())
    }

    /// The end state: every step seen, nothing still held, and every posted fact consumed, once.
    fn finish(&self, ticks: u64) -> Result<(), String> {
        if let Some(k) = self.marked.iter().position(|m| !m) {
            return Err(format!("recorded {ticks} ticks without step {} ({}); use more ticks", k + 1, STEP_NOTES[k]));
        }
        if !self.held.is_empty() {
            return Err(format!("{} fact(s) still held at the end", self.held.len()));
        }
        if self.acked != self.posted {
            return Err(format!("exactly-once broken: posted {}, consumed {}", self.posted, self.acked));
        }
        Ok(())
    }
}

/// Write `path` through a temporary file beside it, renamed into place only when `f` succeeds; on a failure
/// the temporary file is removed, so a failed recording leaves nothing to play.
async fn write_atomically<F, Fut>(path: &Path, f: F) -> Result<(), Box<dyn std::error::Error>>
where
    F: FnOnce(PathBuf) -> Fut,
    Fut: std::future::Future<Output = Result<(), Box<dyn std::error::Error>>>,
{
    if let Some(dir) = path.parent().filter(|d| !d.as_os_str().is_empty()) {
        std::fs::create_dir_all(dir)?;
    }
    let name = path.file_name().ok_or("--record needs a file name")?.to_string_lossy();
    let tmp = path.with_file_name(format!(".{name}.tmp"));
    match f(tmp.clone()).await {
        Ok(()) => Ok(std::fs::rename(&tmp, path)?),
        Err(e) => {
            let _ = std::fs::remove_file(&tmp);
            Err(e)
        }
    }
}

/// The recorder: the same inverter, readers and executors on one board, ticked in a fixed order with
/// a fixed seed and simulated time. Each tick writes three `/state` lines: after the readers' `rd`,
/// after the executors' acks and claims, and after the inverter's posts.
async fn record(path: PathBuf, ticks: u64) -> Result<(), Box<dyn std::error::Error>> {
    let mut out = std::io::BufWriter::new(std::fs::File::create(&path)?);
    writeln!(out, "{}", rec_header(ticks))?;

    // No `http_port`, no dashboard, no `ui/viz`: the recorder serves nothing.
    let port = mycelium::test_util::alloc_port();
    let agent = Arc::new(GossipAgent::new(NodeId::new("127.0.0.1", port)?, {
        let mut cfg = GossipConfig::default();
        cfg.bind_port = port;
        cfg.cluster_name = Some("microgrid".to_string());
        cfg
    }));
    agent.start().await?;
    let bb = Blackboard::new(
        Arc::clone(&agent),
        { let mut board = BoardConfig::default(); board.namespace = Arc::from("microgrid"); board.role = BoardRole::Primary; board },
    )
    .await?;
    let surplus = Predicate::new().eq("kind", "surplus");

    let mut st = VizState { exactly_once_ok: true, ..Default::default() };
    let mut check = RecCheck::default();
    let mut rng = REC_SEED;
    let mut execs = ["community-battery", "ev-charger"].map(|name| RecExecutor {
        name,
        holding: None,
        rng: name.bytes().fold(0xf00d_babe_u64, |a, b| a.wrapping_mul(31).wrapping_add(b as u64)) | 1,
    });
    let post_until = rec_post_until(ticks);
    let mut lines = 0u64;

    for tick in 0..ticks {
        // ── Phase 1: forecaster + tariff `rd` the pool together; neither removes anything. ──
        let (seen_f, seen_t) = tokio::join!(bb.read(&surplus), bb.read(&surplus));
        st.forecaster_sees = seen_f?.len();
        st.tariff_sees = seen_t?.len();
        let step = (st.forecaster_sees > 0 && st.forecaster_sees == st.tariff_sees).then_some(2);
        let readers = Some((st.forecaster_sees, st.tariff_sees));
        rec_emit(&mut out, &bb, &surplus, &mut st, &mut check, tick, 0, step, None, readers).await?;
        lines += 1;

        // ── Phase 2: executors ack what they finished charging, then the idle ones claim. ──
        let mut acked = false;
        for e in execs.iter_mut() {
            if let Some((claim, kwh, due)) = e.holding
                && due <= tick
            {
                bb.ack(claim).await?; // consumed: the board will never hand this fact out again
                check.ack(tick, num(claim.fact))?;
                match e.name {
                    "community-battery" => st.battery_claimed += 1,
                    _ => st.charger_claimed += 1,
                }
                st.recent.push_front((num(claim.fact), kwh, e.name.to_string()));
                st.recent.truncate(RECENT_CAP);
                e.holding = None;
                acked = true;
            }
        }
        let idle: Vec<usize> = (0..execs.len()).filter(|&i| execs[i].holding.is_none()).collect();
        let mut race = None;
        if let [a, b] = idle[..] {
            // Both idle: they claim at once. The board serialises the two claims under one lock, so
            // each fact goes to exactly one of them. The seed picks who asks first.
            let (a, b) = if next_rand(&mut rng) & 1 == 1 { (b, a) } else { (a, b) };
            let (got_a, got_b) = tokio::join!(bb.claim(&surplus), bb.claim(&surplus));
            let (got_a, got_b) = (got_a?, got_b?);
            if got_a.is_some() || got_b.is_some() {
                race = Some(format!(
                    "{}: {}; {}: {}",
                    execs[a].name,
                    got_a.as_ref().map_or("none".to_string(), |c| format!("fact {}", num(c.fact.id))),
                    execs[b].name,
                    got_b.as_ref().map_or("none".to_string(), |c| format!("fact {}", num(c.fact.id))),
                ));
            }
            rec_hold(&mut execs[a], &mut check, got_a, tick)?;
            rec_hold(&mut execs[b], &mut check, got_b, tick)?;
        } else if let [a] = idle[..] {
            let got = bb.claim(&surplus).await?;
            rec_hold(&mut execs[a], &mut check, got, tick)?;
        }
        st.holding = execs
            .iter()
            .filter_map(|e| e.holding.map(|(claim, kwh, _)| (num(claim.fact), kwh, e.name.to_string())))
            .collect();
        let drained = tick >= post_until && st.holding.is_empty() && bb.read(&surplus).await?.is_empty();
        let (step, detail) = if race.is_some() && !check.marked[2] {
            (Some(3), race)
        } else if acked && !check.marked[3] {
            (Some(4), None)
        } else if drained && check.marked[..4].iter().all(|m| *m) {
            (Some(5), None)
        } else {
            (None, None)
        };
        rec_emit(&mut out, &bb, &surplus, &mut st, &mut check, tick, 1, step, detail, None).await?;
        lines += 1;

        // ── Phase 3: the inverter posts surplus onto feeder 4, until it stops at 3/5 of the run. ──
        if tick < post_until {
            for _ in 0..rec_posts_for(tick) {
                let kwh = rand_range(&mut rng, 1.0, 5.0);
                let attrs = BTreeMap::from([
                    ("kind".to_string(), "surplus".to_string()),
                    ("feeder".to_string(), "4".to_string()),
                    ("kwh".to_string(), format!("{kwh:.1}")),
                ]);
                bb.post(attrs, Bytes::from(format!("surplus-{kwh:.1}kwh"))).await?;
                st.posted_total += 1;
                check.post();
            }
        }
        let step = (st.posted_total > 0).then_some(1);
        rec_emit(&mut out, &bb, &surplus, &mut st, &mut check, tick, 2, step, None, None).await?;
        lines += 1;
    }
    out.flush()?;
    bb.shutdown().await;
    agent.shutdown().await;
    check.finish(ticks)?;
    eprintln!(
        "microgrid_viz: recorded {lines} snapshots over {ticks} ticks ({} facts, each consumed once)",
        st.posted_total
    );
    eprintln!(
        "microgrid_viz: held: reads remove nothing; a claimed fact leaves the readable pool; each fact claimed by one \
         executor, acked once; steps 1-5 in order; the pool drained. Not shown: durability (no WAL), failures or \
         partitions (one node, no peers), scale, deployment, authority (claims bypass the claim door), wall-clock \
         timing (simulated ticks)."
    );
    Ok(())
}

/// Take a claim (if any) into the executor; charging lasts 1 to 3 ticks, from its own seed.
fn rec_hold(e: &mut RecExecutor, check: &mut RecCheck, got: Option<Claimed>, tick: u64) -> Result<(), String> {
    if let Some(Claimed { claim, fact }) = got {
        check.claim(tick, num(fact.id))?;
        let charge_ticks = 1 + next_rand(&mut e.rng) % 3;
        e.holding = Some((claim, kwh_of(&fact.attributes), tick + charge_ticks));
    }
    Ok(())
}

/// Refresh the pool from the board, check it, and write one JSON line. `step` is marked only the first time.
#[allow(clippy::too_many_arguments)]
async fn rec_emit(
    out: &mut impl std::io::Write,
    bb: &Arc<Blackboard>,
    surplus: &Predicate,
    st: &mut VizState,
    check: &mut RecCheck,
    tick: u64,
    phase: u64,
    step: Option<usize>,
    detail: Option<String>,
    readers: Option<(usize, usize)>,
) -> Result<(), Box<dyn std::error::Error>> {
    let pool: Vec<(u64, f64)> = bb.read(surplus).await?.iter().map(|f| (num(f.id), kwh_of(&f.attributes))).collect();
    let ids: Vec<u64> = pool.iter().map(|(id, _)| *id).collect();
    check.read(tick, readers, &ids)?;
    st.generation += 1;
    st.available = pool.len();
    st.pool = pool;
    let t = tick * REC_TICK_MS + phase * REC_PHASE_MS;
    let phase_name = ["read", "claim", "post"][phase as usize];
    let mut prefix = format!(r#""t":{t},"tick":{tick},"phase":"{phase_name}","#);
    if let Some(k) = step
        && check.mark(tick, k)?
    {
        let note = match detail {
            Some(d) => format!("{} ({d})", STEP_NOTES[k - 1]),
            None => STEP_NOTES[k - 1].to_string(),
        };
        prefix.push_str(&format!(r#""step":{k},"note":"{note}","#));
    }
    writeln!(out, "{}", st.json_with(&prefix))?;
    Ok(())
}

/// The trace's first line: what was recorded, from which tree, with which settings. A label, not a freshness
/// key. `git_sha` is the commit built: `MYCELIUM_TRACE_GIT_SHA` when set (CI sets it to `git rev-parse HEAD` after
/// checkout, which on a pull request is the merge commit), else CI's `GITHUB_SHA`, which is the same commit.
/// `pr_head_sha` is the pull request's head (`MYCELIUM_TRACE_PR_HEAD_SHA`), only on a pull request. Each is
/// `null` when unset.
fn rec_header(ticks: u64) -> String {
    let hex_env = |name: &str| {
        std::env::var(name)
            .ok()
            .filter(|v| !v.is_empty() && v.bytes().all(|b| b.is_ascii_hexdigit()))
            .map_or("null".to_string(), |v| format!("\"{v}\""))
    };
    let git_sha = match hex_env("MYCELIUM_TRACE_GIT_SHA") {
        unset if unset == "null" => hex_env("GITHUB_SHA"),
        sha => sha,
    };
    let pr_head = hex_env("MYCELIUM_TRACE_PR_HEAD_SHA");
    let lock = hex_env("MYCELIUM_TRACE_CARGO_LOCK_SHA256");
    let target = format!("{}-{}", std::env::consts::ARCH, std::env::consts::OS);
    let version = env!("CARGO_PKG_VERSION");
    let features: Vec<String> = [("gateway", cfg!(feature = "gateway")), ("metrics", cfg!(feature = "metrics"))]
        .iter()
        .filter(|(_, on)| *on)
        .map(|(name, _)| format!("\"{name}\""))
        .collect();
    let recorded_by = if std::env::var("CI").is_ok_and(|v| v == "true") { "ci" } else { "local" };
    format!(
        r#"{{"format":"{TRACE_FORMAT}","version":{TRACE_VERSION},"source":"recorded","example":"microgrid_viz","git_sha":{git_sha},"pr_head_sha":{pr_head},"crate_version":"{version}","target":"{target}","run":"cargo run -p mycelium-blackboard --example microgrid_viz -- --record <path> --ticks {ticks}","cargo_lock_sha256":{lock},"features":[{}],"config":{{"seed":"{REC_SEED:#018x}","ticks":{ticks},"tick_ms":{REC_TICK_MS},"phase_ms":{REC_PHASE_MS},"post_until_tick":{},"posts":"1 on tick 0, then per 16 ticks: 2 per tick for 8, 1 every 4th tick for 8","charge_ticks":[1,3]}},"steps":{},"recorded_by":"{recorded_by}"}}"#,
        features.join(","),
        rec_post_until(ticks),
        STEP_NOTES.len(),
    )
}

#[cfg(test)]
mod tests {
    //! The recorder's outcome checks, fed runs that go wrong (`cargo test -p mycelium-blackboard --example
    //! microgrid_viz`; no node starts). Each would pass a broken board if its check were missing.
    use super::*;

    /// A run that shows everything the page claims: steps 1 to 5 in order, two facts each claimed once and
    /// acked once, the pool drained.
    fn good() -> RecCheck {
        let mut c = RecCheck::default();
        c.post();
        c.mark(0, 1).unwrap();
        c.post();
        c.read(1, Some((2, 2)), &[10, 11]).unwrap();
        c.mark(1, 2).unwrap();
        c.claim(1, 10).unwrap();
        c.claim(1, 11).unwrap();
        c.read(1, None, &[]).unwrap();
        c.mark(1, 3).unwrap();
        c.ack(2, 10).unwrap();
        c.mark(2, 4).unwrap();
        c.ack(3, 11).unwrap();
        c.mark(3, 5).unwrap();
        c
    }

    #[test]
    fn a_run_that_shows_every_claim_passes() {
        good().finish(60).unwrap();
    }

    #[test]
    fn a_fact_claimed_twice_fails() {
        let mut c = RecCheck::default();
        c.claim(1, 10).unwrap();
        assert!(c.claim(2, 10).unwrap_err().contains("claimed twice"));
    }

    #[test]
    fn a_lost_fact_fails() {
        let mut c = good();
        c.post(); // posted and never claimed
        assert!(c.finish(60).unwrap_err().contains("posted 3, consumed 2"));
    }

    #[test]
    fn an_ack_of_a_fact_not_held_fails() {
        let mut c = good();
        assert!(c.ack(4, 10).unwrap_err().contains("without being held"));
    }

    #[test]
    fn a_fact_still_held_at_the_end_fails() {
        let mut c = good();
        c.post();
        c.claim(4, 12).unwrap();
        assert!(c.finish(60).unwrap_err().contains("still held"));
    }

    #[test]
    fn steps_out_of_order_fail() {
        let mut c = RecCheck::default();
        c.mark(0, 1).unwrap();
        assert!(c.mark(1, 3).unwrap_err().contains("step 3 reached before step 2"));
    }

    #[test]
    fn a_missing_step_fails() {
        let mut c = RecCheck::default();
        for k in 1..=4 {
            c.mark(0, k).unwrap();
        }
        assert!(c.finish(60).unwrap_err().contains("without step 5"));
    }

    #[test]
    fn a_destructive_read_fails() {
        let c = RecCheck::default();
        assert!(c.read(1, Some((3, 3)), &[10, 11]).unwrap_err().contains("a read changed the pool"));
    }

    #[test]
    fn a_claimed_fact_that_is_still_readable_fails() {
        let mut c = RecCheck::default();
        c.claim(1, 10).unwrap();
        assert!(c.read(1, None, &[10, 11]).unwrap_err().contains("fact 10 is claimed but still readable"));
    }

    #[test]
    fn a_failed_recording_leaves_no_trace() {
        let rt = tokio::runtime::Builder::new_current_thread().build().unwrap();
        let dir = std::env::temp_dir().join(format!("microgrid-viz-test-{}", std::process::id()));
        let path = dir.join("trace.jsonl");
        let failed = rt.block_on(write_atomically(&path, |tmp| async move {
            std::fs::write(&tmp, "{\"format\":\"mycelium-flow-trace\"}\n")?;
            Err::<(), Box<dyn std::error::Error>>("an assertion failed".into())
        }));
        assert!(failed.is_err());
        assert!(!path.exists(), "a failed recording left a trace at the path");
        assert_eq!(std::fs::read_dir(&dir).unwrap().count(), 0, "a failed recording left its temporary file");
        rt.block_on(write_atomically(&path, |tmp| async move { Ok(std::fs::write(&tmp, "ok\n")?) })).unwrap();
        assert_eq!(std::fs::read_to_string(&path).unwrap(), "ok\n");
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn live_mode_ignores_unknown_arguments_and_record_mode_does_not() {
        let args = |a: &[&str]| a.iter().map(|s| s.to_string()).collect::<Vec<_>>();
        assert!(matches!(parse_args(args(&["--verbose"])), Ok(Mode::Live)));
        assert!(parse_args(args(&["--record", "x.jsonl", "--ticks", "120", "--verbose"])).is_err());
        assert!(parse_args(args(&["--record", "x.jsonl", "--ticks", "18446744073709551615"])).is_err());
        assert!(matches!(parse_args(args(&["--record", "x.jsonl", "--ticks", "120"])), Ok(Mode::Record { ticks: 120, .. })));
    }
}
