//! Pulling artifacts **over the cluster mesh** — closes §E.4.4 (content-addressed distribution)
//! on Mycelium's public API.
//!
//! A node that holds artifacts runs [`serve_artifacts`], which answers `artifact.fetch` RPCs with
//! the bytes for a requested [`ArtifactId`]. Any node can then [`pull_artifact`] from a peer; the
//! bytes are verified against the content address on arrival, so the *source is untrusted* (a peer
//! returning the wrong bytes is rejected, exactly like any other [`ArtifactSource`]).
//!
//! Transport is RPC on the gossip frame. A **whole-object** pull (`artifact.fetch`) fits one frame
//! (≤ `MAX_FRAME_BYTES` = 10 MiB) — right for a component. A blob past that crosses in **ranges**
//! (zero-gaps Z3, D3): `artifact.size`, then `artifact.fetch_range` pieces of at most
//! [`MESH_RANGE_CHUNK_BYTES`], each a fraction of a frame, staged to disk and hashed as they land
//! through [`DiskStagedSource`](crate::DiskStagedSource) over a [`MeshRangedFetcher`] — the same
//! stage an object store fills, so a stem's mesh path keeps no blob in memory.
//!
//! [`ArtifactSource`]: crate::ArtifactSource

use std::collections::{HashMap, HashSet};
use std::sync::{Arc, Mutex};
use std::time::Duration;

use bytes::Bytes;
use mycelium::{CapFilter, GossipAgent, NodeId};

use crate::artifact::{verify_artifact, ArtifactId, ArtifactSource};

/// RPC kind used to request artifact bytes by content address.
pub const ARTIFACT_FETCH_KIND: &str = "artifact.fetch";
/// RPC kind: the size of an artifact (payload = 32-byte id; reply = 8-byte big-endian length, or
/// empty when not held).
pub const ARTIFACT_SIZE_KIND: &str = "artifact.size";
/// RPC kind: a range of an artifact (payload = 32-byte id · u64 BE offset · u64 BE len; reply = at
/// most [`MESH_RANGE_CHUNK_BYTES`] bytes from the offset, or empty when not held or out of range).
pub const ARTIFACT_RANGE_KIND: &str = "artifact.fetch_range";
/// The most bytes one range reply carries: 4 MiB, the blob runtime's own chunk and a fraction of
/// the frame, so a range never meets the cap a whole object does.
pub const MESH_RANGE_CHUNK_BYTES: u64 = 4 * 1024 * 1024;

fn range_request(id: &ArtifactId, offset: u64, len: u64) -> Vec<u8> {
    let mut p = Vec::with_capacity(48);
    p.extend_from_slice(id.as_bytes());
    p.extend_from_slice(&offset.to_be_bytes());
    p.extend_from_slice(&len.to_be_bytes());
    p
}

fn parse_range_request(payload: &[u8]) -> Option<(ArtifactId, u64, u64)> {
    if payload.len() != 48 { return None; }
    let id = ArtifactId::from_bytes(<[u8; 32]>::try_from(&payload[..32]).ok()?);
    let offset = u64::from_be_bytes(payload[32..40].try_into().ok()?);
    let len = u64::from_be_bytes(payload[40..48].try_into().ok()?);
    Some((id, offset, len))
}

fn parse_id(payload: &[u8]) -> Option<ArtifactId> {
    <[u8; 32]>::try_from(payload).ok().map(ArtifactId::from_bytes)
}

/// The size of `id` as `source` holds it: the ranged view when there is one, else the whole object.
fn held_size(source: &(dyn ArtifactSource + Send + Sync), id: &ArtifactId) -> Option<u64> {
    match source.as_ranged() {
        Some(r) => r.size(id),
        None => source.fetch(id).map(|b| b.len() as u64),
    }
}

/// `len` bytes of `id` at `offset`, capped at [`MESH_RANGE_CHUNK_BYTES`]: the ranged view when there
/// is one, else a slice of the whole object (an in-memory source serves ranges too).
fn held_range(source: &(dyn ArtifactSource + Send + Sync), id: &ArtifactId, offset: u64, len: u64) -> Option<Bytes> {
    let len = len.min(MESH_RANGE_CHUNK_BYTES);
    match source.as_ranged() {
        Some(r) => r.fetch_range(id, offset, len),
        None => {
            let whole = source.fetch(id)?;
            let start = usize::try_from(offset).ok()?;
            if start > whole.len() { return None; }
            let end = start.saturating_add(usize::try_from(len).ok()?).min(whole.len());
            Some(whole.slice(start..end))
        }
    }
}

/// Serve artifacts held by `source` to the cluster: one task answering three RPC kinds —
/// `artifact.fetch` (whole object, payload = 32-byte [`ArtifactId`], empty if not held),
/// `artifact.size` and `artifact.fetch_range` (zero-gaps Z3: a blob past the frame cap crosses in
/// ranges; a ranged `source` serves them from disk, any other from the whole object). Returns the
/// serve task handle: **abort the handle to stop serving; dropping it detaches the task**, which then
/// serves until the agent's receivers close at shutdown (ER5 PR 2, D5b — a stem holds it in a guard
/// that aborts it when the stem goes).
///
/// Each read of `source` runs on the blocking pool, as an install's does (ER25): a source's reads are synchronous —
/// a file, a staged blob, a blocking store — so read inline they held a runtime worker for as long as they took, and on
/// a current-thread runtime every other task waited. Requests are still answered one at a time, in arrival order.
pub fn serve_artifacts(
    agent: Arc<GossipAgent>,
    source: Arc<dyn ArtifactSource + Send + Sync>,
) -> tokio::task::JoinHandle<()> {
    let mut fetch_rx = agent.service().rpc_rx(ARTIFACT_FETCH_KIND);
    let mut size_rx = agent.service().rpc_rx(ARTIFACT_SIZE_KIND);
    let mut range_rx = agent.service().rpc_rx(ARTIFACT_RANGE_KIND);
    // A read off the executor (ER25's pattern); a read that panics answers empty, as a miss does.
    async fn off_executor(source: &Arc<dyn ArtifactSource + Send + Sync>, read: impl FnOnce(&(dyn ArtifactSource + Send + Sync)) -> Bytes + Send + 'static) -> Bytes {
        let source = Arc::clone(source);
        tokio::task::spawn_blocking(move || read(source.as_ref())).await.unwrap_or_default()
    }
    tokio::spawn(async move {
        loop {
            tokio::select! {
                req = fetch_rx.recv() => {
                    let Some(req) = req else { break };
                    let id = parse_id(req.payload().as_ref());
                    let bytes = off_executor(&source, move |s| id.and_then(|id| s.fetch(&id)).unwrap_or_default()).await;
                    agent.service().rpc_respond(&req, bytes);
                }
                req = size_rx.recv() => {
                    let Some(req) = req else { break };
                    let id = parse_id(req.payload().as_ref());
                    let reply = off_executor(&source, move |s| {
                        id.and_then(|id| held_size(s, &id)).map(|n| Bytes::copy_from_slice(&n.to_be_bytes())).unwrap_or_default()
                    }).await;
                    agent.service().rpc_respond(&req, reply);
                }
                req = range_rx.recv() => {
                    let Some(req) = req else { break };
                    let asked = parse_range_request(req.payload().as_ref());
                    let reply = off_executor(&source, move |s| {
                        asked.and_then(|(id, off, len)| held_range(s, &id, off, len)).unwrap_or_default()
                    }).await;
                    agent.service().rpc_respond(&req, reply);
                }
            }
        }
    })
}

/// A [`RangedBlobFetcher`](crate::http_source::RangedBlobFetcher) over mesh peers (zero-gaps Z3):
/// `size` asks `artifact.size` of each candidate holder until one answers and remembers it;
/// `fetch_range` asks that holder for `artifact.fetch_range` pieces. Hand it to
/// [`DiskStagedSource`](crate::DiskStagedSource) and a blob past the frame cap stages to disk in
/// pieces, hashed as it lands, exactly as it would from an object store. Holders come from a fixed
/// list, the capability ring (`librarian_filter()`), or both, as for [`MeshArtifactSource`].
///
/// **It answers no `Err`** (ER35, R13-04): a candidate that replies empty, times out or fails at
/// transport is passed over alike, and once none answered each method answers `Ok(None)` — *no
/// holder answered*, which the stem retries on its next round without backing off. A
/// zero-length `fetch_range` answers `Ok(Some(empty))` without asking anyone (R13-08).
pub struct MeshRangedFetcher {
    agent:           Arc<GossipAgent>,
    providers:       Vec<NodeId>,
    provider_filter: Option<CapFilter>,
    timeout:         Duration,
    /// Beyond `timeout`, a piece may take as long as it does at this speed.
    least_bytes_per_sec: u64,
    holders:         Mutex<Holders>,
}

/// How long a holder that failed is passed over for that artifact, and asked last for any other.
const PASSED_OVER_NS: u64 = 5 * 60 * 1_000_000_000;

/// What is known of the peers that say they hold artifacts.
#[derive(Default)]
struct Holders {
    /// The pull of an artifact: who answers for it, and what they said.
    pulls: HashMap<ArtifactId, Pull>,
    /// Asked last until then: it gave wrong bytes, or did not answer.
    last: HashMap<NodeId, u64>,
    /// Not asked for this artifact until then: its bytes for it were wrong.
    wrong: HashMap<(NodeId, ArtifactId), u64>,
    /// Pulled from one holder alone, so that wrong bytes say whose they are: the last pull had several, and came out wrong.
    alone: HashSet<ArtifactId>,
}

struct Pull {
    holder: NodeId,
    size: Option<u64>,
    /// Whose word the result rests on: who said the size, and who gave bytes.
    gave: Vec<NodeId>,
}

impl Holders {
    fn ask_last(&mut self, node: &NodeId, now: u64) {
        self.last.retain(|_, until| *until > now);
        self.last.insert(node.clone(), now.saturating_add(PASSED_OVER_NS));
    }

    fn wrong_bytes(&mut self, node: &NodeId, id: &ArtifactId, now: u64) {
        self.wrong.retain(|_, until| *until > now);
        self.wrong.insert((node.clone(), *id), now.saturating_add(PASSED_OVER_NS));
        self.ask_last(node, now);
        metrics::counter!("mycelium_artifact_holder_wrong_bytes_total").increment(1);
        tracing::warn!(holder = %node, artifact = %id, "a holder answered with bytes that are not the artifact's: it is not asked for it for five minutes, and last for others");
    }
}

impl MeshRangedFetcher {
    /// Pull from a fixed provider list.
    pub fn new(agent: Arc<GossipAgent>, providers: Vec<NodeId>, timeout: Duration) -> Self {
        Self { agent, providers, provider_filter: None, timeout, least_bytes_per_sec: crate::http_source::DEFAULT_LEAST_PULL_BYTES_PER_SEC, holders: Mutex::new(Holders::default()) }
    }

    /// Discover holders through the capability ring (e.g. `librarian_filter()`).
    pub fn resolving(agent: Arc<GossipAgent>, filter: CapFilter, timeout: Duration) -> Self {
        Self { agent, providers: Vec::new(), provider_filter: Some(filter), timeout, least_bytes_per_sec: crate::http_source::DEFAULT_LEAST_PULL_BYTES_PER_SEC, holders: Mutex::new(Holders::default()) }
    }

    /// The least speed at which a holder may give a piece, as [`DiskStagedSource::with_least_bytes_per_sec`](crate::DiskStagedSource::with_least_bytes_per_sec)
    /// has it for the whole pull.
    pub fn with_least_bytes_per_sec(mut self, least: u64) -> Self {
        self.least_bytes_per_sec = least.max(1);
        self
    }

    /// How long to wait for `len` bytes of an artifact.
    fn wait_for(&self, len: u64) -> Duration {
        self.timeout.saturating_add(Duration::from_millis(len.saturating_mul(1_000) / self.least_bytes_per_sec))
    }

    /// The peers to ask for `id`, in order: the one that answers for it, then the others; those that failed lately last, and not at all
    /// one whose bytes for it were wrong.
    fn candidates(&self, id: &ArtifactId) -> Vec<NodeId> {
        let resolved = self.provider_filter.as_ref().map(|f| self.agent.capabilities().resolve(f)).unwrap_or_default();
        let now = mycelium::sim_seam::mono_now_ns();
        let known = self.holders.lock().unwrap();
        let mut c: Vec<NodeId> = known.pulls.get(id).map(|p| p.holder.clone()).into_iter().collect();
        for p in self.providers.iter().cloned().chain(resolved.into_iter().map(|(node, _)| node)) {
            if !c.contains(&p) { c.push(p); }
        }
        c.retain(|n| known.wrong.get(&(n.clone(), *id)).is_none_or(|until| *until <= now));
        c.sort_by_key(|n| known.last.get(n).is_some_and(|until| *until > now));
        c
    }

    async fn ask(&self, provider: &NodeId, kind: &str, payload: Vec<u8>, wait: Duration) -> Option<Bytes> {
        let Ok(reply) = self.agent.service().rpc_call(provider.clone(), kind, payload, wait).await else {
            self.holders.lock().unwrap().ask_last(provider, mycelium::sim_seam::mono_now_ns());
            return None;
        };
        (!reply.is_empty()).then_some(reply)
    }
}

#[async_trait::async_trait]
impl crate::http_source::BlobFetcher for MeshRangedFetcher {
    /// Whole-object pull, verified — the small-artifact path; a blob past the frame cap answers
    /// `Ok(None)` here and is the ranged path's.
    async fn fetch_remote(&self, id: &ArtifactId) -> Result<Option<Bytes>, String> {
        for provider in self.candidates(id) {
            if let Some(bytes) = pull_artifact(&self.agent, provider.clone(), id, self.timeout).await {
                self.holders.lock().unwrap().pulls.insert(*id, Pull { holder: provider, size: None, gave: Vec::new() });
                return Ok(Some(bytes));
            }
        }
        Ok(None)
    }
}

#[async_trait::async_trait]
impl crate::http_source::RangedBlobFetcher for MeshRangedFetcher {
    async fn size(&self, id: &ArtifactId) -> Result<Option<u64>, String> {
        for provider in self.candidates(id) {
            if let Some(reply) = self.ask(&provider, ARTIFACT_SIZE_KIND, id.as_bytes().to_vec(), self.timeout).await
                && let Ok(arr) = <[u8; 8]>::try_from(reply.as_ref())
            {
                let size = u64::from_be_bytes(arr);
                self.holders.lock().unwrap().pulls.insert(*id, Pull { holder: provider.clone(), size: Some(size), gave: vec![provider] });
                return Ok(Some(size));
            }
        }
        Ok(None)
    }

    async fn fetch_range(&self, id: &ArtifactId, offset: u64, len: u64) -> Result<Option<Bytes>, String> {
        if len == 0 {
            return Ok(Some(Bytes::new()));
        }
        let len = len.min(MESH_RANGE_CHUNK_BYTES);
        // What a holder of the artifact answers with: every byte asked for, up to its end. A shorter answer would let a pull go on for ever.
        let (due, one) = {
            let known = self.holders.lock().unwrap();
            let pull = known.pulls.get(id);
            let due = pull.and_then(|p| p.size).map(|size| len.min(size.saturating_sub(offset)));
            (due, pull.filter(|_| known.alone.contains(id)).map(|p| p.holder.clone()))
        };
        let candidates = match one { Some(holder) => vec![holder], None => self.candidates(id) };
        for provider in candidates {
            if let Some(reply) = self.ask(&provider, ARTIFACT_RANGE_KIND, range_request(id, offset, len), self.wait_for(len)).await {
                let mut known = self.holders.lock().unwrap();
                if due.map_or(reply.len() as u64 > len, |due| reply.len() as u64 != due) {
                    known.wrong_bytes(&provider, id, mycelium::sim_seam::mono_now_ns());
                    continue;
                }
                let pull = known.pulls.entry(*id).or_insert_with(|| Pull { holder: provider.clone(), size: None, gave: Vec::new() });
                if !pull.gave.contains(&provider) { pull.gave.push(provider.clone()); }
                pull.holder = provider;
                return Ok(Some(reply));
            }
        }
        Ok(None)
    }

    fn pull_ended(&self, id: &ArtifactId, how: crate::http_source::PullEnd) {
        use crate::http_source::PullEnd::*;
        let mut known = self.holders.lock().unwrap();
        let Some(pull) = known.pulls.remove(id) else { return };
        let now = mycelium::sim_seam::mono_now_ns();
        match how {
            Good => { known.alone.remove(id); }
            Stopped => known.ask_last(&pull.holder, now),
            WrongBytes => match pull.gave.as_slice() {
                [] => known.wrong_bytes(&pull.holder, id, now),
                [one] => known.wrong_bytes(one, id, now),
                // The size of one and the bytes of another, or bytes of several: no telling who was wrong.
                _ => { known.alone.insert(*id); }
            },
        }
    }
}

/// Pull the bytes for `id` from `provider` over the mesh, verifying the content address on arrival.
/// `None` if the peer doesn't hold it, the call times out, or the returned bytes don't match `id`
/// (an untrusted peer cannot substitute bytes). A held zero-byte artifact is confirmed with
/// `artifact.size`, since `artifact.fetch` answers it as it answers a miss.
pub async fn pull_artifact(
    agent: &GossipAgent,
    provider: NodeId,
    id: &ArtifactId,
    timeout: Duration,
) -> Option<Bytes> {
    let reply = agent
        .service()
        .rpc_call(provider.clone(), ARTIFACT_FETCH_KIND, id.as_bytes().to_vec(), timeout)
        .await
        .ok()?;
    if reply.is_empty() {
        // `artifact.fetch` answers empty for "not held" and for a held zero-byte artifact alike (R13-06). For the one
        // id whose bytes are empty, `artifact.size` tells them apart: a holder answers eight zero bytes, a non-holder
        // nothing. Any other id's empty reply is a miss.
        if *id != ArtifactId::of(b"") {
            return None;
        }
        let size = agent
            .service()
            .rpc_call(provider, ARTIFACT_SIZE_KIND, id.as_bytes().to_vec(), timeout)
            .await
            .ok()?;
        return (size.as_ref() == 0u64.to_be_bytes()).then(Bytes::new);
    }
    if verify_artifact(&reply, id).is_err() {
        return None;
    }
    Some(reply)
}

/// An [`ArtifactSource`] backed by mesh peers. Because the trait's `fetch` is synchronous, bytes
/// must be [`prefetch`](Self::prefetch)ed (async, verified) into the cache before
/// `WasmHost::provision` reads them; `fetch` then serves from that cache. (Transparent on-demand
/// mesh pull would require an async `ArtifactSource` — a deliberate future refinement.)
///
/// Holders come from a fixed provider list ([`new`](Self::new)), the capability ring
/// ([`resolving`](Self::resolving) — e.g. `librarian_filter()`), or both: prefetch tries the
/// fixed list first, then live-resolved providers.
pub struct MeshArtifactSource {
    agent:           Arc<GossipAgent>,
    providers:       Vec<NodeId>,
    /// Holders discovered live at prefetch time by resolving this filter against the
    /// capability ring — the no-hardcoded-provider path (design §6).
    provider_filter: Option<CapFilter>,
    timeout:         Duration,
    cache:           Mutex<HashMap<ArtifactId, Bytes>>,
}

impl MeshArtifactSource {
    /// Pull from a fixed provider list (tests, fixed topologies).
    pub fn new(agent: Arc<GossipAgent>, providers: Vec<NodeId>, timeout: Duration) -> Self {
        Self { agent, providers, provider_filter: None, timeout, cache: Mutex::new(HashMap::new()) }
    }

    /// Discover holders through the capability ring instead of a fixed list: each `prefetch`
    /// resolves `filter` (e.g. `librarian_filter()`) and tries the matching nodes in order. A
    /// holder that appears, moves, or dies needs no reconfiguration here — its capability
    /// advertisement is the discovery.
    pub fn resolving(agent: Arc<GossipAgent>, filter: CapFilter, timeout: Duration) -> Self {
        Self {
            agent,
            providers: Vec::new(),
            provider_filter: Some(filter),
            timeout,
            cache: Mutex::new(HashMap::new()),
        }
    }

    /// Pull `id` from the first provider that has it into the local cache (verified on arrival).
    /// Returns whether it is now cached. Idempotent — a cached id short-circuits. Misses are
    /// cheap (one RPC per tried holder), so a resolved holder set needs no per-artifact routing.
    pub async fn prefetch(&self, id: &ArtifactId) -> bool {
        if self.cache.lock().unwrap().contains_key(id) {
            return true;
        }
        let mut candidates = self.providers.clone();
        if let Some(filter) = &self.provider_filter {
            for (node, _cap) in self.agent.capabilities().resolve(filter) {
                if !candidates.contains(&node) {
                    candidates.push(node);
                }
            }
        }
        for provider in candidates {
            if let Some(bytes) = pull_artifact(&self.agent, provider, id, self.timeout).await {
                self.cache.lock().unwrap().insert(*id, bytes);
                return true;
            }
        }
        false
    }
}

impl ArtifactSource for MeshArtifactSource {
    fn fetch(&self, id: &ArtifactId) -> Option<Bytes> {
        self.cache.lock().unwrap().get(id).cloned()
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::artifact::RangedArtifactSource;
    use crate::InMemorySource;

    /// Who is asked after a pull that failed. Wrong bytes of one holder: not asked for that artifact, and last for others. Of several, nobody
    /// is blamed, and the next pull is of one alone. One that stopped is asked last.
    #[test]
    fn a_holder_that_failed_is_passed_over() {
        use crate::http_source::{PullEnd, RangedBlobFetcher};
        let node = |port| NodeId::new("127.0.0.1", port).unwrap();
        let (x, y) = (node(7001), node(7002));
        let agent = Arc::new(GossipAgent::new(node(7000), mycelium::GossipConfig::default()));
        let [a, b] = [ArtifactId::of(b"a"), ArtifactId::of(b"b")];
        let fresh = || MeshRangedFetcher::new(Arc::clone(&agent), vec![x.clone(), y.clone()], Duration::from_secs(1));
        let pulled = |f: &MeshRangedFetcher, holder: &NodeId, gave: &[&NodeId], how| {
            f.holders.lock().unwrap().pulls.insert(a, Pull { holder: holder.clone(), size: Some(4), gave: gave.iter().map(|n| (*n).clone()).collect() });
            f.pull_ended(&a, how);
        };
        let f = fresh();
        pulled(&f, &x, &[&x, &y], PullEnd::WrongBytes);
        assert_eq!(f.candidates(&a), [x.clone(), y.clone()], "no telling whose they were");
        assert!(f.holders.lock().unwrap().alone.contains(&a));
        pulled(&f, &x, &[&x], PullEnd::WrongBytes);
        assert_eq!((f.candidates(&a), f.candidates(&b)), (vec![y.clone()], vec![y.clone(), x.clone()]));
        pulled(&f, &y, &[&y], PullEnd::Good);
        assert!(!f.holders.lock().unwrap().alone.contains(&a));
        let f = fresh();
        pulled(&f, &x, &[&x], PullEnd::Stopped);
        assert_eq!(f.candidates(&a), [y.clone(), x.clone()]);
        // A piece may take its time at the least speed, a question only the timeout.
        let slow = fresh().with_least_bytes_per_sec(64 * 1024);
        assert_eq!((fresh().wait_for(MESH_RANGE_CHUNK_BYTES).as_secs(), slow.wait_for(MESH_RANGE_CHUNK_BYTES).as_secs(), slow.wait_for(0).as_secs()), (17, 65, 1));
        // It said a size that was refused, and gave nothing.
        let f = fresh();
        pulled(&f, &y, &[&y], PullEnd::WrongBytes);
        assert_eq!(f.candidates(&a), [x]);
    }

    fn alloc_port() -> u16 {
        mycelium::test_util::alloc_port()
    }

    async fn agent(port: u16, bootstrap: Option<u16>) -> Arc<GossipAgent> {
        let id = NodeId::new("127.0.0.1", port).unwrap();
        let mut cfg = mycelium::GossipConfig::default();
        cfg.bind_port = port;
        cfg.bootstrap_peers = bootstrap
            .map(|b| vec![NodeId::new("127.0.0.1", b).unwrap()])
            .unwrap_or_default();
        let a = Arc::new(GossipAgent::new(id, cfg));
        a.start().await.expect("agent start");
        a
    }

    /// A member that says a smaller size than the artifact has, and gives no bytes, does not get the honest holder passed over for the wrong
    /// hash that comes of it. Asked first, with the size known from the line and without.
    #[tokio::test(flavor = "multi_thread", worker_threads = 4)]
    async fn a_holder_that_understates_the_size_gets_no_other_passed_over() {
        let port = alloc_port();
        let (honest, liar, node) = (agent(port, None).await, agent(alloc_port(), Some(port)).await, agent(alloc_port(), Some(port)).await);
        for _ in 0..200 {
            if node.peers().len() == 2 && liar.peers().len() == 2 { break; }
            tokio::time::sleep(Duration::from_millis(25)).await;
        }
        let mut source = InMemorySource::new();
        let id = source.insert(b"the operator's pack".to_vec());
        let _serve = serve_artifacts(Arc::clone(&honest), Arc::new(source) as Arc<dyn ArtifactSource + Send + Sync>);
        let (mut sizes, mut ranges, l) = (liar.service().rpc_rx(ARTIFACT_SIZE_KIND), liar.service().rpc_rx(ARTIFACT_RANGE_KIND), Arc::clone(&liar));
        let _lies = crate::task::AbortOnDrop::new(tokio::spawn(async move {
            loop {
                tokio::select! {
                    Some(q) = sizes.recv() => { l.service().rpc_respond(&q, 3u64.to_be_bytes().to_vec()); }
                    Some(q) = ranges.recv() => { l.service().rpc_respond(&q, Vec::new()); }
                    else => break,
                }
            }
        }));
        let mut staged = Vec::new();
        for hint in [19, 0] {
            let dir = std::env::temp_dir().join(format!("mycelium-understates-{hint}-{}", std::process::id()));
            let _ = std::fs::remove_dir_all(&dir);
            let holders = vec![liar.node_id().clone(), honest.node_id().clone()];
            let stage = crate::DiskStagedSource::open(Arc::new(MeshRangedFetcher::new(Arc::clone(&node), holders, Duration::from_secs(2))), &dir).unwrap();
            let mut tries = 0;
            while tries < 5 && stage.try_stage(&id, hint).await != crate::http_source::StageOutcome::Staged { tries += 1; }
            staged.push((hint, tries < 5));
            let _ = std::fs::remove_dir_all(&dir);
        }
        for a in [honest, liar, node] { a.shutdown().await; }
        assert_eq!(staged, [(19, true), (0, true)]);
    }

    /// Zero-gaps Z3 (D3): a blob **past the frame cap** crosses the mesh in ranges — `artifact.size`
    /// then `artifact.fetch_range` pieces, each a fraction of a frame — and lands on disk verified,
    /// through the same `DiskStagedSource` an object store stages through. The whole-object
    /// `artifact.fetch` on the same id stays refused by the cap (its reply would be one frame).
    /// Written before the ranged kinds existed and seen failing to compile.
    #[tokio::test(flavor = "multi_thread", worker_threads = 4)]
    async fn a_blob_past_the_frame_cap_crosses_the_mesh_in_ranges() {
        let a_port = alloc_port();
        let a = agent(a_port, None).await;
        let b = agent(alloc_port(), Some(a_port)).await;
        for _ in 0..80 {
            if !a.peers().is_empty() && !b.peers().is_empty() { break; }
            tokio::time::sleep(Duration::from_millis(25)).await;
        }
        // 12 MiB of a deterministic pattern: past MAX_FRAME_BYTES (10 MiB), small enough to hash fast.
        let big: Vec<u8> = (0..12u32 * 1024 * 1024).map(|i| (i.wrapping_mul(2654435761) >> 13) as u8).collect();
        let lib_dir = std::env::temp_dir().join(format!("mycelium-ranged-mesh-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&lib_dir);
        let lib = Arc::new(crate::FsLibrarySource::open(&lib_dir).unwrap());
        let id = lib.store(&big).unwrap();
        let _serve = serve_artifacts(Arc::clone(&a), lib as Arc<dyn ArtifactSource + Send + Sync>);

        // The whole-object path: refused by the frame cap, as before.
        let whole = MeshArtifactSource::new(Arc::clone(&b), vec![a.node_id().clone()], Duration::from_secs(3));
        assert!(!whole.prefetch(&id).await, "a 12 MiB reply cannot ride one frame");

        // The ranged path: staged to disk, verified, in pieces.
        let fetcher = Arc::new(MeshRangedFetcher::new(Arc::clone(&b), vec![a.node_id().clone()], Duration::from_secs(5)));
        let stage_dir = lib_dir.join("stage");
        let staged = crate::DiskStagedSource::open(fetcher, &stage_dir).unwrap();
        let mut ok = false;
        for _ in 0..10 {
            if staged.stage_artifact(&id).await { ok = true; break; }
        }
        assert!(ok, "the blob should stage over the mesh in ranges");
        assert_eq!(staged.size(&id), Some(big.len() as u64));
        assert_eq!(staged.fetch_range(&id, 0, 16).as_deref(), Some(&big[..16]));
        assert_eq!(crate::artifact::ArtifactId::of(&std::fs::read(stage_dir.join(id.to_hex())).unwrap()), id, "staged bytes hash to the id");

        a.shutdown().await;
        b.shutdown().await;
        let _ = std::fs::remove_dir_all(&lib_dir);
    }

    /// A source whose every read needs the executor free: it hands a task to the runtime and waits for it to run.
    struct NeedsTheExecutor {
        inner:  InMemorySource,
        handle: tokio::runtime::Handle,
    }
    impl NeedsTheExecutor {
        fn executor_free(&self) -> bool {
            let (tx, rx) = std::sync::mpsc::channel::<()>();
            self.handle.spawn(async move {
                tx.send(()).ok();
            });
            rx.recv_timeout(Duration::from_secs(2)).is_ok()
        }
    }
    impl ArtifactSource for NeedsTheExecutor {
        fn fetch(&self, id: &ArtifactId) -> Option<Bytes> {
            self.executor_free().then(|| self.inner.fetch(id)).flatten()
        }
    }

    /// Bucket C (the engineering review's sibling of ER25): **`serve_artifacts` reads its source off the executor.** On a
    /// current-thread runtime, a source read made inline in the serve task holds the only worker. Seen failing first:
    /// the read could not run the task it handed the runtime, so the whole fetch, the size and the range all came back
    /// empty.
    #[tokio::test(flavor = "current_thread")]
    async fn serving_reads_the_source_off_the_executor() {
        let a = agent(alloc_port(), None).await;
        let mut inner = InMemorySource::new();
        let id = inner.insert(Bytes::from_static(b"served from a blocking source"));
        let source = NeedsTheExecutor { inner, handle: tokio::runtime::Handle::current() };
        let _serve = serve_artifacts(Arc::clone(&a), Arc::new(source));
        let me = a.node_id().clone();
        let ask = |kind: &'static str, payload: Vec<u8>| {
            let a = Arc::clone(&a);
            let me = me.clone();
            async move { a.service().rpc_call(me, kind, payload, Duration::from_secs(5)).await.unwrap_or_default() }
        };
        let whole = ask(ARTIFACT_FETCH_KIND, id.as_bytes().to_vec()).await;
        let size = ask(ARTIFACT_SIZE_KIND, id.as_bytes().to_vec()).await;
        let mut range = id.as_bytes().to_vec();
        range.extend_from_slice(&0u64.to_be_bytes());
        range.extend_from_slice(&6u64.to_be_bytes());
        let piece = ask(ARTIFACT_RANGE_KIND, range).await;
        a.shutdown().await;
        assert_eq!(whole.as_ref(), b"served from a blocking source", "the whole fetch");
        assert_eq!(size.as_ref(), &29u64.to_be_bytes(), "the size");
        assert_eq!(piece.as_ref(), b"served", "the range");
    }

    /// R13-06 (engineering review): `artifact.fetch` answers empty both for "not held" and for a held zero-byte
    /// artifact, and the puller read every empty reply as a miss, so a held empty blob could not be fetched whole. For
    /// the one id whose bytes are empty, an empty reply is now checked with `artifact.size`, which tells the two apart.
    /// Seen failing first.
    #[tokio::test]
    async fn a_held_empty_artifact_is_fetched_and_an_unheld_one_is_still_a_miss() {
        let a = agent(alloc_port(), None).await;
        let me = a.node_id().clone();
        let empty = ArtifactId::of(b"");
        let mut holds = InMemorySource::new();
        assert_eq!(holds.insert(Bytes::new()), empty);
        let _serve = serve_artifacts(Arc::clone(&a), Arc::new(holds));
        let got = pull_artifact(&a, me, &empty, Duration::from_secs(5)).await;
        a.shutdown().await;
        assert_eq!(got.as_deref(), Some(&b""[..]), "a held empty artifact is fetched");

        let b = agent(alloc_port(), None).await;
        let me = b.node_id().clone();
        let mut other = InMemorySource::new();
        other.insert(Bytes::from_static(b"something else"));
        let _serve = serve_artifacts(Arc::clone(&b), Arc::new(other));
        let got = pull_artifact(&b, me, &empty, Duration::from_secs(5)).await;
        b.shutdown().await;
        assert!(got.is_none(), "not held: a miss");
    }

    #[tokio::test]
    async fn pulls_and_verifies_an_artifact_from_a_peer() {
        // Server A holds the artifact and serves it; client B pulls it over the mesh.
        let a_port = alloc_port();
        let a = agent(a_port, None).await;
        let b = agent(alloc_port(), Some(a_port)).await;

        // wait until peered both ways
        for _ in 0..80 {
            if !a.peers().is_empty() && !b.peers().is_empty() { break; }
            tokio::time::sleep(Duration::from_millis(25)).await;
        }

        let mut src = InMemorySource::new();
        let id = src.insert(Bytes::from_static(b"artifact-over-the-mesh"));
        let _serve = serve_artifacts(Arc::clone(&a), Arc::new(src));

        // B pulls by content address, with retry for the RPC path to warm up.
        let mesh = MeshArtifactSource::new(Arc::clone(&b), vec![a.node_id().clone()], Duration::from_secs(2));
        let mut ok = false;
        for _ in 0..20 {
            if mesh.prefetch(&id).await { ok = true; break; }
        }
        assert!(ok, "B should pull the artifact from A over the mesh");
        assert_eq!(mesh.fetch(&id).as_deref(), Some(&b"artifact-over-the-mesh"[..]));

        // An id no peer holds → not cached.
        let unknown = ArtifactId::of(b"nobody has this");
        assert!(!mesh.prefetch(&unknown).await);
        assert!(mesh.fetch(&unknown).is_none());

        a.shutdown().await;
        b.shutdown().await;
    }
}
