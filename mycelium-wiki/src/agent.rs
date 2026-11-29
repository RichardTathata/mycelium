//! The **coordination layer** (Phase 2) — the Mycelium side. A group's wiki is served by a single elected
//! **curator** discovered on the capability ring, with emergent ring-failover. The curator serialises
//! writes (drains the evaporating KV proposal queue and applies each to the store — the single writer
//! of record) and advertises the store location; every agent **reads the store directly**. Because the
//! store is node-independent, failover transfers nothing: a promoted curator resumes against the
//! *same* store and re-drains the *same* proposals.
//!
//! Feature-gated (`control-plane`) so Phase 1's pure data plane stays Mycelium-agnostic.

use std::collections::BTreeMap;
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};
use std::time::Duration;

use parking_lot::Mutex;
use tokio::task::JoinHandle;

use mycelium::{CapFilter, Capability, CapabilityReg, GossipAgent, NodeId};

use crate::broker::{AccessError, AccessReply, Membership, StoreGrant};
use crate::lint::{structural_lint, LintReport, SemanticLinter};
use crate::model::{mint_fresh_section_id, remint_section_id, Page, Predicate, Section, SectionId, SectionRef, WikiError};
use crate::reconcile::{DirectReconciler, ProposalEdit, Reconciler};
use crate::store::WikiStore;

/// A node's intended role in a group's wiki (mirrors `TupleRole` / `BoardRole`).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum WikiRole {
    /// Advertise as candidate, settle, then become curator (the ring's negotiated election rule —
    /// `mycelium::election`; rendezvous once every candidate can compute it) or a reader that
    /// watches for the curator to evaporate. No coordinator assigns roles.
    Auto,
    /// Force the curator role (single serving writer) — for a deployment that pins it.
    Curator,
    /// Read-only: never writes, never curates; reads the store directly and can still `propose`.
    Reader,
}

/// Configuration for an agent-backed [`Wiki`].
#[derive(Debug, Clone)]
pub struct WikiConfig {
    /// The group this wiki is scoped to (the capability + KV namespace segment).
    pub group:          Arc<str>,
    pub role:           WikiRole,
    /// Capability advertisement / refresh interval (also the failover-detection granularity).
    pub cap_refresh:    Duration,
    /// How often the curator drains the proposal queue.
    pub drain_interval: Duration,
    /// How often the curator runs the lint pass (the group-function health check).
    pub lint_interval:  Duration,
}

impl WikiConfig {
    pub fn new(group: impl Into<Arc<str>>) -> Self {
        Self {
            group: group.into(),
            role: WikiRole::Auto,
            cap_refresh: Duration::from_secs(2),
            drain_interval: Duration::from_millis(200),
            lint_interval: Duration::from_secs(30),
        }
    }
    pub fn role(mut self, role: WikiRole) -> Self { self.role = role; self }
}

/// The curator's decision logic, bundled so a single [`Wiki::with_brain`] constructor carries both the
/// [`Reconciler`] (how proposals merge) and the optional semantic [`SemanticLinter`] (LLM
/// self-consistency). The structural lint is always on and needs no brain. [`Default`] is the no-LLM
/// curator: append-merge, structural lint only.
pub struct CuratorBrain {
    pub reconciler:    Box<dyn Reconciler>,
    pub semantic_lint: Option<Box<dyn SemanticLinter>>,
    /// The membership gate the curator applies to store-access requests (default [`Membership::Open`]).
    pub membership:    Membership,
    /// Optional best-effort projection sink, notified after each applied drain round (e.g. the
    /// [`GitMirror`](crate::sink) under feature `git-mirror`). Never load-bearing: sink failures are
    /// the sink's to log; the apply neither waits on nor depends on it.
    pub change_sink:   Option<Arc<dyn crate::sink::ChangeSink>>,
    /// Optional claim-check source for **bulk ingest** (council-substrate Phase 4): where the
    /// curator fetches a staged [`IngestBatch`](crate::IngestBatch) when a worker submits a
    /// reference. Absent ⇒ the ingest RPC surface is not served.
    pub batch_source:  Option<Arc<dyn crate::ingest::BatchSource>>,
}

impl Default for CuratorBrain {
    fn default() -> Self {
        Self {
            reconciler: Box::new(DirectReconciler), semantic_lint: None,
            membership: Membership::Open, change_sink: None, batch_source: None,
        }
    }
}

impl CuratorBrain {
    /// A brain with a custom reconciler and no semantic lint.
    pub fn new(reconciler: Box<dyn Reconciler>) -> Self {
        Self { reconciler, ..Self::default() }
    }
    /// Add the LLM self-consistency pass to the periodic lint.
    #[deprecated(since = "2.33.0", note = "no caller, test, SDK or document in the repository references it (post-360 hardening row J, 2026-10-12); kept on the 2.x line — open an issue if you use it and it will be undeprecated")]
    pub fn with_semantic_lint(mut self, linter: Box<dyn SemanticLinter>) -> Self {
        self.semantic_lint = Some(linter);
        self
    }
    /// Set the curator's membership gate for store-access requests.
    pub fn with_membership(mut self, membership: Membership) -> Self {
        self.membership = membership;
        self
    }
    /// Attach a best-effort [`ChangeSink`](crate::sink::ChangeSink) projection (design:
    /// `docs/design/wiki-git-store.md`).
    pub fn with_change_sink(mut self, sink: Arc<dyn crate::sink::ChangeSink>) -> Self {
        self.change_sink = Some(sink);
        self
    }
    /// Configure the claim-check [`BatchSource`](crate::ingest::BatchSource) — enables the bulk
    /// ingest surface (`wiki.{group}.ingest`) while this node curates.
    pub fn with_batch_source(mut self, source: Arc<dyn crate::ingest::BatchSource>) -> Self {
        self.batch_source = Some(source);
        self
    }
}

/// Errors from the bulk-ingest path ([`Wiki::ingest`] / [`Wiki::submit_batch`]).
#[derive(Debug)]
pub enum IngestError {
    /// `ingest` was called on a node that is not currently the curator.
    NotCurator,
    /// No [`BatchSource`](crate::ingest::BatchSource) is configured on this curator.
    NoBatchSource,
    /// No curator is currently discoverable on the capability ring.
    NoCurator,
    /// The batch source could not produce the referenced batch.
    Fetch(String),
    /// The store failed mid-apply (the batch is resubmittable — applied pages re-apply as no-ops).
    Store(String),
    /// The RPC to the curator failed.
    Rpc(String),
    /// The curator's reply did not decode, or reported an error.
    Remote(String),
}

impl std::fmt::Display for IngestError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            IngestError::NotCurator    => write!(f, "wiki ingest: this node is not the curator"),
            IngestError::NoBatchSource => write!(f, "wiki ingest: no batch source configured"),
            IngestError::NoCurator     => write!(f, "wiki ingest: no curator discoverable"),
            IngestError::Fetch(e)      => write!(f, "wiki ingest: fetching the batch failed: {e}"),
            IngestError::Store(e)      => write!(f, "wiki ingest: store error mid-apply (resubmit): {e}"),
            IngestError::Rpc(e)        => write!(f, "wiki ingest: rpc to curator failed: {e}"),
            IngestError::Remote(e)     => write!(f, "wiki ingest: curator reported: {e}"),
        }
    }
}
impl std::error::Error for IngestError {}

/// The ingest RPC's wire reply.
#[derive(serde::Serialize, serde::Deserialize)]
struct IngestReply {
    ok:      bool,
    error:   Option<String>,
    summary: Option<crate::ingest::IngestSummary>,
}

/// A queued edit proposal — serialised into `wiki/{group}/proposal/{id}` (evaporating soft-state).
#[derive(Debug, Clone, serde::Serialize, serde::Deserialize)]
struct WireProposal {
    page:       String,
    section:    SectionId,
    heading:    String,
    body:       String,
    #[serde(default)]
    attributes: BTreeMap<String, String>,
    author:     String,
    /// **Additive** (ER40): the proposer minted `section` for a new section. A curator that finds the id
    /// already on the page with other content stores the proposal under a fresh id instead of merging it
    /// over the published section. Omitted when false, and absent from an older proposer's record (read
    /// as an edit, as before); an older curator ignores it.
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    create:     bool,
}

/// One drain's worth of proposals for a single section: the KV keys to tombstone once applied, and the
/// edits in queue order for the [`Reconciler`].
#[derive(Default)]
struct SectionBatch {
    keys:  Vec<Arc<str>>,
    edits: Vec<ProposalEdit>,
}

/// An agent-backed group wiki: propose/read/query over a coordinator-free curator discovered on the
/// capability ring, with emergent failover. The **data plane** is the injected [`WikiStore`] (each
/// node holds a handle to the *same* node-independent store). Construct after `agent.start()`.
pub struct Wiki<S: WikiStore + 'static> {
    agent:            Arc<GossipAgent>,
    cfg:              WikiConfig,
    store:            Arc<S>,
    /// How the curator merges a batch of same-section proposals (Phase 3). Default: the deterministic
    /// append-merge ([`DirectReconciler`]); a custom [`CuratorBrain`] injects the LLM curator.
    reconciler:       Box<dyn Reconciler>,
    /// The optional LLM self-consistency lint (structural lint is always on, needs no injection).
    semantic_lint:    Option<Box<dyn SemanticLinter>>,
    /// The curator's membership gate for store-access requests (only consulted while curating).
    membership:       Membership,
    /// Optional projection sink, notified after each applied drain round (best-effort, never
    /// load-bearing — see `docs/design/wiki-git-store.md`).
    change_sink:      Option<Arc<dyn crate::sink::ChangeSink>>,
    /// Optional claim-check source for bulk ingest (Phase 4); enables the ingest RPC while curating.
    batch_source:     Option<Arc<dyn crate::ingest::BatchSource>>,
    /// The latest lint report (refreshed each lint tick while curating) — the group-function output.
    last_lint:        Mutex<LintReport>,
    /// Set whenever the curator writes the store; the periodic lint loop only runs a (whole-corpus)
    /// pass when this is set, so an idle wiki does **no** lint work (the Run-32 scalability fix). Starts
    /// `true` so the curator establishes a baseline over any pre-existing corpus on startup.
    lint_dirty:       AtomicBool,
    /// How many lint passes the curator has run (observability + the dirty-skip regression test).
    lint_passes:      AtomicU64,
    /// Applies refused by the deployment write gate (GitStore `validate_cmd`, council-substrate
    /// Phase 3) — each refusal drops its proposals with the findings logged.
    gate_refusals:    AtomicU64,
    is_curator:       AtomicBool,
    curator_reg:      Mutex<Option<CapabilityReg>>,
    candidate_reg:    Mutex<Option<CapabilityReg>>,
    /// The per-handle mint sequence (ER40): with the node's HLC stamp, it makes every section id and
    /// proposal key this handle mints fresh — across concurrent callers, and where the HLC saturates.
    mint_seq:         AtomicU64,
    /// Create proposals the curator stored under a fresh id because their id was already in use (ER40).
    section_id_remints: AtomicU64,
    /// Proposals the curator dropped because its store refused their page path or section id (ER41).
    path_refusals:    AtomicU64,
    /// Long-lived tasks that outlive a single curatorship (the election / sentinel / reader watch).
    tasks:            Mutex<Vec<JoinHandle<()>>>,
    /// The current curatorship's loops (drain / lint / broker). Held separately from `tasks` so a
    /// step-down ([`resign`](Self::resign)) can stop *just* these without touching the sentinel that
    /// triggered it. Aborted on both `resign` and `shutdown`.
    curator_tasks:    Mutex<Vec<JoinHandle<()>>>,
}

impl<S: WikiStore + 'static> Wiki<S> {
    /// Construct with the default (no-LLM) curator — append-merge reconcile + structural lint — and
    /// start whatever the role needs.
    pub async fn new(agent: Arc<GossipAgent>, cfg: WikiConfig, store: Arc<S>) -> Arc<Self> {
        Self::with_brain(agent, cfg, store, CuratorBrain::default()).await
    }

    /// Construct with a custom [`Reconciler`] and no semantic lint (convenience over [`with_brain`]).
    pub async fn with_reconciler(
        agent: Arc<GossipAgent>, cfg: WikiConfig, store: Arc<S>, reconciler: Box<dyn Reconciler>,
    ) -> Arc<Self> {
        Self::with_brain(agent, cfg, store, CuratorBrain::new(reconciler)).await
    }

    /// Construct with a full [`CuratorBrain`] (reconciler + optional semantic lint) and start whatever
    /// the role needs.
    pub async fn with_brain(
        agent: Arc<GossipAgent>, cfg: WikiConfig, store: Arc<S>, brain: CuratorBrain,
    ) -> Arc<Self> {
        let w = Arc::new(Self {
            agent,
            cfg,
            store,
            reconciler:       brain.reconciler,
            semantic_lint:    brain.semantic_lint,
            membership:       brain.membership,
            change_sink:      brain.change_sink,
            batch_source:     brain.batch_source,
            last_lint:        Mutex::new(LintReport::default()),
            lint_dirty:       AtomicBool::new(true),
            lint_passes:      AtomicU64::new(0),
            gate_refusals:    AtomicU64::new(0),
            is_curator:       AtomicBool::new(false),
            curator_reg:      Mutex::new(None),
            candidate_reg:    Mutex::new(None),
            mint_seq:         AtomicU64::new(0),
            section_id_remints: AtomicU64::new(0),
            path_refusals:    AtomicU64::new(0),
            tasks:            Mutex::new(Vec::new()),
            curator_tasks:    Mutex::new(Vec::new()),
        });
        match w.cfg.role {
            WikiRole::Curator => w.become_curator(),
            WikiRole::Reader  => {}
            WikiRole::Auto    => {
                let me = Arc::clone(&w);
                w.tasks.lock().push(tokio::spawn(async move { me.run_election().await }));
            }
        }
        w
    }

    /// The group this wiki is scoped to.
    pub fn group(&self) -> &Arc<str> { &self.cfg.group }
    /// Is this node currently the serving curator?
    pub fn is_curator(&self) -> bool { self.is_curator.load(Ordering::Acquire) }
    /// The store handle (reads go here directly — the data plane).
    pub fn store(&self) -> &Arc<S> { &self.store }
    /// The underlying agent (used by the MCP tool registration in [`crate::mcp`]).
    pub(crate) fn agent(&self) -> &Arc<GossipAgent> { &self.agent }

    /// Stop this node's wiki background tasks (election / curator drain / lint / failover-watch) and
    /// retract its capability advertisements. **Idempotent.**
    ///
    /// This is required for a `Wiki` to be reclaimed: each background loop holds an `Arc<Self>` and
    /// runs unconditionally, so without `shutdown` the `Wiki` sits in a strong-reference cycle and its
    /// tasks run until the agent's runtime ends — a leak for any process that creates and discards
    /// wikis. Mirrors `Blackboard::shutdown`. Aborting the tasks releases their `Arc<Self>`, breaking
    /// the cycle.
    pub async fn shutdown(&self) {
        let mut handles: Vec<JoinHandle<()>> = std::mem::take(&mut *self.tasks.lock());
        handles.extend(std::mem::take(&mut *self.curator_tasks.lock()));
        for h in &handles {
            h.abort();
        }
        for h in handles {
            let _ = h.await; // await cancellation so the task's Arc<Self> is dropped before we return
        }
        *self.curator_reg.lock() = None; // drop the CapabilityReg → retract the ad
        *self.candidate_reg.lock() = None;
        self.is_curator.store(false, Ordering::Release);
    }

    /// Read a page directly from the store (any role — reads never go through the curator).
    pub fn read(&self, page: &str) -> Result<Option<Page>, WikiError> { self.store.read(page) }
    /// Query sections by attribute directly from the store.
    pub fn query(&self, pred: &Predicate) -> Result<Vec<SectionRef>, WikiError> { self.store.query(pred) }

    /// **Request store access** from the curator — the one-time broker handshake. Resolves the elected
    /// curator, RPCs it, and (if the curator's membership gate grants this node) returns a [`StoreGrant`]
    /// naming *where* to read. After this, open the store and read **directly** — the broker is not on
    /// the read path. The curator self-grants. Idempotent; safe to retry on [`AccessError::NoCurator`]
    /// (failover in progress) or [`AccessError::Rpc`] (transient).
    pub async fn request_store_access(&self) -> Result<StoreGrant, AccessError> {
        let group = self.cfg.group.to_string();
        if self.is_curator() {
            return Ok(StoreGrant { group, location: self.store.location() }); // I hold the store
        }
        let curator = self.resolve_role("curator").into_iter().next().ok_or(AccessError::NoCurator)?;
        let kind = format!("wiki.{}.access", self.cfg.group);
        let raw = self.agent.service()
            .rpc_call(curator, kind, Vec::<u8>::new(), Duration::from_secs(5))
            .await
            .map_err(|e| AccessError::Rpc(e.to_string()))?;
        let reply: AccessReply = serde_json::from_slice(&raw).map_err(|e| AccessError::Decode(e.to_string()))?;
        match (reply.granted, reply.location) {
            (true, Some(location)) => Ok(StoreGrant { group, location }),
            _                      => Err(AccessError::Denied),
        }
    }

    /// The most recent lint report (the curator refreshes it after a change; empty until the first
    /// pass, and on a non-curator node). Advisory — findings are surfaced, never auto-applied.
    pub fn last_lint(&self) -> LintReport { self.last_lint.lock().clone() }

    /// How many lint passes the curator has run since construction. Observability, and the anchor for
    /// the dirty-skip regression test (an idle wiki does not advance this).
    pub fn lint_pass_count(&self) -> u64 { self.lint_passes.load(Ordering::Relaxed) }

    /// Applies refused by the deployment write gate (`GitStore::validate_cmd`, council-substrate
    /// Phase 3). Each refusal dropped its proposal batch with the findings in the `warn!` log.
    pub fn gate_refusals(&self) -> u64 {
        self.gate_refusals.load(Ordering::Relaxed)
    }

    /// **Curator-local bulk ingest** (Phase 4): fetch the referenced batch from the configured
    /// [`BatchSource`](crate::ingest::BatchSource) and apply it in batch order through the normal
    /// write path — the write gate runs per page (refusals are recorded in the summary, not fatal),
    /// the lint re-arms, and the change sink gets one round for the batch. Deterministic and
    /// resubmittable (see [`crate::ingest::apply_batch`]).
    pub fn ingest(&self, reference: &str) -> Result<crate::ingest::IngestSummary, IngestError> {
        if !self.is_curator() {
            return Err(IngestError::NotCurator);
        }
        let source = self.batch_source.as_ref().ok_or(IngestError::NoBatchSource)?;
        let batch = source.fetch(reference).map_err(IngestError::Fetch)?;
        let summary = crate::ingest::apply_batch(self.store.as_ref(), &batch)
            .map_err(|e| IngestError::Store(e.to_string()))?;
        if summary.applied > 0 {
            self.lint_dirty.store(true, Ordering::Release);
            if let Some(sink) = &self.change_sink {
                sink.round_applied(&crate::sink::AppliedRound {
                    group:     self.cfg.group.to_string(),
                    pages:     batch.pages.iter().map(|p| p.path.clone()).collect(),
                    proposals: summary.applied,
                    authors:   vec![batch.source.clone()],
                });
            }
        }
        for finding in &summary.findings {
            tracing::warn!(group = %self.cfg.group, reference, finding,
                "wiki: ingest page refused by the write gate");
        }
        if summary.applied > 0
            && let Err(e) = self.store.publish()
        {
            // P6.3, best-effort: the batch is committed local truth; the next round or ingest
            // retries the publish.
            tracing::warn!(group = %self.cfg.group, reference, error = %e, "wiki: publish after ingest failed");
        }
        Ok(summary)
    }

    /// **Curator-local right-to-erasure** — remove `page` from the system of record via
    /// [`WikiStore::remove_page`], through the same single-writer discipline as every other store
    /// mutation. Curator-only (an `Err` on any other node): erasure is an *authorized operator
    /// action*, so it is deliberately **not** exposed as a mesh RPC or gateway route — the caller
    /// runs it on the curating node. Returns whether the page existed. Synchronous (store I/O) —
    /// call via `spawn_blocking` from async contexts.
    ///
    /// The change sink is deliberately **not** notified: a projection (e.g. `GitMirror`) keeps the
    /// erased content in its git *history*, so a tip-removal commit there would misrepresent the
    /// erasure — the projection side of the procedure is delete-the-mirror + `rebuild()`, per the
    /// sink's documented erasure procedure and `docs/operations/data-erasure.md`.
    pub fn erase_page(&self, page: &str, label: &str) -> Result<bool, WikiError> {
        if !self.is_curator() {
            return Err(WikiError::Io(std::io::Error::other(
                "wiki erase: this node is not the curator (erasure is a curator-local action)",
            )));
        }
        let existed = self.store.remove_page(page, label)?;
        if existed {
            self.lint_dirty.store(true, Ordering::Release);
            if let Err(e) = self.store.publish() {
                // P6.3, best-effort: the removal is committed local truth; the next applied
                // round or ingest retries the publish.
                tracing::warn!(group = %self.cfg.group, page, error = %e,
                    "wiki: publish after erase failed");
            }
        }
        Ok(existed)
    }

    /// **Worker-side submission** (Phase 4): send a staged batch.s *reference* to the group.s
    /// curator over point-to-point RPC — the claim-check flow; the payload itself never rides the
    /// mesh. The curator fetches from its own [`BatchSource`](crate::ingest::BatchSource) and
    /// replies with the [`IngestSummary`](crate::ingest::IngestSummary). Membership-gated like
    /// store access.
    ///
    /// **Sizing contract (P6.6): a batch = one meeting.** The per-meeting boundary commit, the
    /// batch-atomic write gate, and the default 60 s timeout are all sized to that unit; a
    /// council-scale payload belongs in many meeting batches, not one giant one. For an unusually
    /// large meeting use [`submit_batch_with_timeout`](Self::submit_batch_with_timeout) — the
    /// curator applies (and commits, and publishes) the whole batch before replying.
    pub async fn submit_batch(&self, reference: &str) -> Result<crate::ingest::IngestSummary, IngestError> {
        self.submit_batch_with_timeout(reference, Duration::from_secs(60)).await
    }

    /// [`submit_batch`](Self::submit_batch) with an explicit RPC deadline.
    pub async fn submit_batch_with_timeout(
        &self, reference: &str, timeout: Duration,
    ) -> Result<crate::ingest::IngestSummary, IngestError> {
        if self.is_curator() {
            return self.ingest(reference); // local fast path — no RPC to ourselves
        }
        let curator = self.resolve_role("curator").into_iter().next().ok_or(IngestError::NoCurator)?;
        let kind = format!("wiki.{}.ingest", self.cfg.group);
        let raw = self.agent.service()
            .rpc_call(curator, kind, reference.as_bytes().to_vec(), timeout)
            .await
            .map_err(|e| IngestError::Rpc(e.to_string()))?;
        let reply: IngestReply =
            serde_json::from_slice(&raw).map_err(|e| IngestError::Remote(e.to_string()))?;
        match (reply.ok, reply.summary) {
            (true, Some(summary)) => Ok(summary),
            _ => Err(IngestError::Remote(reply.error.unwrap_or_else(|| "unspecified".into()))),
        }
    }

    /// Run a lint pass now over the whole corpus: the always-on [`structural_lint`] plus the injected
    /// semantic pass (if any). Stores and returns the report. Any node may call it on demand; the
    /// curator's loop runs it only after a write (see `lint_dirty`).
    pub async fn lint_now(&self) -> LintReport {
        self.lint_passes.fetch_add(1, Ordering::Relaxed);
        let pages = self.read_all_pages();
        let mut report = structural_lint(&pages);
        if let Some(linter) = &self.semantic_lint {
            report.findings.extend(linter.lint(&pages).await);
        }
        if !report.is_clean() {
            tracing::warn!(group = %self.cfg.group, findings = report.len(), "wiki: lint findings");
        }
        *self.last_lint.lock() = report.clone();
        report
    }

    /// Read every page the store lists (skipping any that error) — the corpus snapshot the lint runs on.
    fn read_all_pages(&self) -> Vec<Page> {
        self.store.list_pages().unwrap_or_default().into_iter()
            .filter_map(|path| self.store.read(&path).ok().flatten())
            .collect()
    }

    /// A fresh `(stamp, seq)` pair (ER40): the node's HLC, ticked — strictly greater than every stamp the
    /// node has handed out, so distinct across concurrent callers and across handles on one node, and
    /// across a restart while the wall clock does not step back past the previous process — and this
    /// handle's sequence. The tick goes through the node's clock (a prepared write's stamp; nothing is
    /// written), never a direct clock read.
    fn fresh_stamp(&self) -> (u64, u64) {
        let op = mycelium::OperationId::new("wiki-mint");
        let stamp = self.agent.kv().prepare_write(&op, "wiki-mint", &[]).stamp;
        (stamp, self.mint_seq.fetch_add(1, Ordering::Relaxed))
    }

    /// Mint a fresh, stable section id for a **new** section on `page`. Every call returns an id not
    /// minted before on this node (ER40: it used to repeat until the next `propose`, and to restart per
    /// handle). [`propose_new`](Self::propose_new) mints and proposes in one step and marks the proposal
    /// as a creation, which a curator honours if the id turns out to be in use.
    pub fn new_section_id(&self, page: &str) -> SectionId {
        let (stamp, seq) = self.fresh_stamp();
        mint_fresh_section_id(&self.cfg.group, page, stamp, seq, self.agent.node_id().id_hash())
    }

    /// **Propose** an edit to `section` on `page` (a fresh id from [`new_section_id`](Self::new_section_id)
    /// for a new section, or an existing id for an edit). Writes an evaporating proposal to KV; the
    /// curator drains and applies it. Returns the proposal key.
    pub fn propose(
        &self, page: &str, section: SectionId, heading: impl Into<String>, body: impl Into<String>,
        attributes: BTreeMap<String, String>,
    ) -> String {
        self.enqueue(page, section, heading.into(), body.into(), attributes, false)
    }

    /// **Propose a new section** on `page`: mint its id and propose it as a creation (ER40). Returns the
    /// minted id and the proposal key. The curator stores it under that id — or, if the page already
    /// holds the id with other content (an id another node minted badly, an id a client chose, or a
    /// restart whose wall clock stepped back), under a fresh one derived from the proposal key, counted on
    /// [`section_id_remints`](Self::section_id_remints); it never merges a creation over a published section.
    pub fn propose_new(
        &self, page: &str, heading: impl Into<String>, body: impl Into<String>, attributes: BTreeMap<String, String>,
    ) -> (SectionId, String) {
        let section = self.new_section_id(page);
        let key = self.propose_create(page, section.clone(), heading, body, attributes);
        (section, key)
    }

    /// **Propose a creation under an id minted earlier** (a draft that took its id from
    /// [`new_section_id`](Self::new_section_id) before it was submitted): as [`propose`](Self::propose), but marked
    /// `create`, so the curator re-mints rather than merges if the id turns out to be in use. Returns the proposal key.
    pub fn propose_create(
        &self, page: &str, section: SectionId, heading: impl Into<String>, body: impl Into<String>,
        attributes: BTreeMap<String, String>,
    ) -> String {
        self.enqueue(page, section, heading.into(), body.into(), attributes, true)
    }

    /// Proposals this node, as curator, dropped because the store refused their page path or section id (ER41) —
    /// counted per section batch, as [`gate_refusals`](Self::gate_refusals) is.
    pub fn path_refusals(&self) -> u64 { self.path_refusals.load(Ordering::Relaxed) }

    /// Whether the store would refuse a proposal for `page` (and `section`) by its name — for a front door to
    /// answer at once rather than queue a proposal the curator will drop (ER41). See
    /// [`WikiStore::check_write_path`].
    pub fn check_proposal_path(&self, page: &str, section: Option<&str>) -> Result<(), WikiError> {
        self.store.check_write_path(page, section)
    }

    /// Create proposals this node, as curator, stored under a fresh id because theirs was in use (ER40).
    pub fn section_id_remints(&self) -> u64 { self.section_id_remints.load(Ordering::Relaxed) }

    fn enqueue(
        &self, page: &str, section: SectionId, heading: String, body: String, attributes: BTreeMap<String, String>,
        create: bool,
    ) -> String {
        // Globally-unique proposal key: node hash + the node's HLC stamp + this handle's sequence — never
        // a key an earlier handle or process used (ER40: `{node}-{counter}` restarted at `-0`, so a new
        // handle's first proposal overwrote one still queued, or was tombstoned by a drain of the old one).
        // An older proposer's `{node}-{n}` keys are still drained: the drain reads any key under the prefix.
        let (stamp, seq) = self.fresh_stamp();
        let key = format!(
            "wiki/{}/proposal/{:x}-{stamp:x}-{seq}", self.cfg.group, self.agent.node_id().id_hash(),
        );
        let p = WireProposal {
            page: page.to_string(), section, heading, body,
            attributes, author: self.agent.node_id().to_string(), create,
        };
        if let Ok(bytes) = serde_json::to_vec(&p) {
            let _ = self.agent.kv().set(key.clone(), bytes);
        }
        key
    }

    // ── roles ─────────────────────────────────────────────────────────────────

    fn resolve_role(&self, role: &str) -> Vec<NodeId> {
        self.resolve_role_pairs(role).into_iter().map(|(n, _)| n).collect()
    }

    /// The same resolve, keeping each candidate's `Capability` — the election reads the advertised
    /// rule attribute, which `resolve_role` throws away.
    fn resolve_role_pairs(&self, role: &str) -> Vec<(NodeId, Capability)> {
        let filter = CapFilter::new("wiki", format!("{}.{role}", self.cfg.group));
        self.agent.capabilities().resolve(&filter)
    }

    fn become_curator(self: &Arc<Self>) {
        // P6.3: bring the store's local view up to date BEFORE serving. A promoted curator on a
        // stale clone is the data-loss path, so a refresh failure REFUSES the curatorship — the
        // node re-arms the reader watch, and another node (or a later retry here) promotes.
        // No-op for inherently-shared stores (Fs/S3).
        if let Err(e) = self.store.refresh() {
            tracing::error!(group = %self.cfg.group, error = %e,
                "wiki: store refresh failed — refusing the curatorship");
            self.watch_and_promote();
            return;
        }
        // The responders' receivers are registered before the curator ad goes out: a node that
        // resolves the new curator and asks at once finds them (a request delivered before a
        // receiver exists is dropped — the `bulk_serve` window, CI run 42371240189).
        let access_rx = self.agent.service().rpc_rx(format!("wiki.{}.access", self.cfg.group));
        let ingest_rx = self.batch_source.is_some()
            .then(|| self.agent.service().rpc_rx(format!("wiki.{}.ingest", self.cfg.group)));
        let reg = self.agent.capabilities().advertise_capability(
            Capability::new("wiki", format!("{}.curator", self.cfg.group)),
            self.cfg.cap_refresh,
        );
        *self.curator_reg.lock() = Some(reg);
        *self.candidate_reg.lock() = None; // retract the candidate ad
        self.is_curator.store(true, Ordering::Release);

        // The single-writer drain loop: drain the proposal queue → apply to the store.
        let me = Arc::clone(self);
        let drain = tokio::spawn(async move {
            let mut tick = tokio::time::interval(me.cfg.drain_interval);
            tick.set_missed_tick_behavior(tokio::time::MissedTickBehavior::Skip);
            loop {
                tick.tick().await;
                me.drain_once().await;
            }
        });
        // The lint loop: the group-function health check runs only on the curator (one lint of record,
        // like one writer of record). Findings are surfaced, never auto-applied. It runs a (whole-corpus)
        // pass **only when the corpus changed** since the last one (`lint_dirty`) — an idle wiki does no
        // lint work (Run-32 scalability fix). `swap(false)` before the pass so a write landing *during*
        // the pass re-arms it for the next tick (no missed change).
        let me = Arc::clone(self);
        let lint = tokio::spawn(async move {
            let mut tick = tokio::time::interval(me.cfg.lint_interval);
            tick.set_missed_tick_behavior(tokio::time::MissedTickBehavior::Skip);
            loop {
                tick.tick().await;
                if me.lint_dirty.swap(false, Ordering::AcqRel) {
                    me.lint_now().await;
                }
            }
        });
        // The access broker: answer store-access requests, gated on membership. Point-to-point RPC so a
        // grant (and, for a real object store, its scoped credential) never floods the cluster.
        let me = Arc::clone(self);
        let mut rx = access_rx;
        let broker = tokio::spawn(async move {
            while let Some(req) = rx.recv().await {
                // `sender()` is the node that sent the request. Through the gateway's raw routes that is the
                // gateway node itself, whatever client asked it to, so membership says nothing about the client;
                // the gateway refuses a client without `wiki:read` before it sends (external review 2026-10-31
                // F1, `mycelium::companion_kind_scope`), and this handler judges the node as it always did.
                let requester = req.sender().to_string();
                let granted = me.membership.permits(&requester);
                let reply = AccessReply { granted, location: granted.then(|| me.store.location()) };
                me.agent.service().rpc_respond(&req, serde_json::to_vec(&reply).unwrap_or_default());
                tracing::info!(group = %me.cfg.group, requester = %requester, granted, "wiki: store-access request");
            }
        });
        // The bulk-ingest responder (Phase 4) — served only when a batch source is configured.
        // Workers submit a claim-check *reference*; the curator fetches + applies + replies with
        // the summary. Membership-gated like store access (the same permits() as the broker).
        let ingest_task = ingest_rx.map(|mut rx| {
            let me = Arc::clone(self);
            tokio::spawn(async move {
                while let Some(req) = rx.recv().await {
                    // As for `access`: the gateway refuses a client without `wiki:write` on the raw routes
                    // before this node's membership is asked (external review 2026-10-31 F1).
                    let requester = req.sender().to_string();
                    let reply = if !me.membership.permits(&requester) {
                        IngestReply { ok: false, error: Some("membership denied".into()), summary: None }
                    } else {
                        let reference = String::from_utf8_lossy(&req.payload()).into_owned();
                        // P6.6: the apply is sync git/store I/O (fetch + commits + publish) —
                        // run it on the blocking pool, not a tokio worker thread.
                        let me2 = Arc::clone(&me);
                        match tokio::task::spawn_blocking(move || me2.ingest(&reference)).await {
                            Ok(Ok(summary)) => IngestReply { ok: true, error: None, summary: Some(summary) },
                            Ok(Err(e))      => IngestReply { ok: false, error: Some(e.to_string()), summary: None },
                            Err(join)       => IngestReply { ok: false, error: Some(format!("ingest task failed: {join}")), summary: None },
                        }
                    };
                    me.agent.service().rpc_respond(&req, serde_json::to_vec(&reply).unwrap_or_default());
                }
            })
        });
        // This curatorship's loops live in `curator_tasks` so a step-down can stop exactly them.
        {
            let mut ct = self.curator_tasks.lock();
            ct.push(drain);
            ct.push(lint);
            ct.push(broker);
            if let Some(t) = ingest_task {
                ct.push(t);
            }
        }

        // Curator sentinel — split-brain reconciliation. The initial election settles on a fixed
        // window, so a lost gossip race can leave *two* nodes self-elected with no recovery (both
        // write the shared store). Apply the ring's election rule continuously, not just at
        // election: if the rule names a different visible curator, this node resigns. Convergence
        // is deterministic — the winner sees itself as the winner and stays; every other steps
        // down. (This said "lowest id wins" until 2026-09-24; the rule below has been rendezvous
        // since the ring stopped handing one node every job — see the note at the match.)
        let me = Arc::clone(self);
        let sentinel = tokio::spawn(async move {
            let self_id = me.agent.node_id().to_string();
            let mut tick = tokio::time::interval(me.cfg.cap_refresh);
            tick.set_missed_tick_behavior(tokio::time::MissedTickBehavior::Delay);
            loop {
                tick.tick().await;
                if !me.is_curator() { return; }
                // **The sentinel must order curators exactly as the election ordered candidates.**
                // Its convergence argument is "the winner sees itself as the winner and stays;
                // every other steps down" — which holds only while both use one ordering. Ordering
                // curators by node id while electing by rendezvous would leave two curators each
                // believing itself correct, and neither resigning.
                let ring = format!("wiki/{}.curator", me.cfg.group);
                let curators = me.resolve_role_pairs("curator");
                match mycelium::election::elect(&ring, &curators) {
                    Some(winner) if winner.to_string() != self_id => { me.resign().await; return; }
                    _ => {}
                }
            }
        });
        self.tasks.lock().push(sentinel);
        tracing::info!(group = %self.cfg.group, "wiki: serving as curator");
    }

    /// Step down in favour of the peer curator the ring's rule picks (split-brain reconciliation).
    /// Stops *this*
    /// curatorship's loops, retracts the curator ad, and returns the node to the reader failover-watch
    /// so it can still be promoted later if the surviving curator evaporates. Never touches `tasks`
    /// (the sentinel that called this lives there and ends by returning).
    async fn resign(self: &Arc<Self>) {
        self.is_curator.store(false, Ordering::Release);
        let handles: Vec<JoinHandle<()>> = std::mem::take(&mut *self.curator_tasks.lock());
        for h in &handles { h.abort(); }
        for h in handles { let _ = h.await; } // drop their Arc<Self> before we re-arm the watch
        *self.curator_reg.lock() = None; // retract the curator ad
        tracing::warn!(group = %self.cfg.group, "wiki: stepped down — another curator wins this ring under the negotiated election rule");
        self.watch_and_promote();
    }

    async fn run_election(self: Arc<Self>) {
        // Which election rules this build can compute, so the ring negotiates rather than
        // flag-days (`mycelium::election`).
        let (attr, value) = mycelium::election::rule_attribute();
        let reg = self.agent.capabilities().advertise_capability(
            Capability::new("wiki", format!("{}.candidate", self.cfg.group)).with(attr, value),
            self.cfg.cap_refresh,
        );
        *self.candidate_reg.lock() = Some(reg);

        // Let candidate ads propagate before deciding (split-brain guard).
        tokio::time::sleep((self.cfg.cap_refresh * 2).max(Duration::from_secs(2))).await;

        loop {
            if !self.resolve_role("curator").is_empty() {
                // A curator exists — become a reader that watches for it to evaporate.
                self.watch_and_promote();
                return;
            }
            // The ring's own name orders the candidates, so a node that won the tuple-space or
            // blackboard election does not automatically win this one too (P10).
            let ring = format!("wiki/{}.curator", self.cfg.group);
            let candidates = self.resolve_role_pairs("candidate");
            let self_id = self.agent.node_id().to_string();
            match mycelium::election::elect(&ring, &candidates) {
                Some(winner) if winner.to_string() == self_id => { self.become_curator(); return; }
                _ => tokio::time::sleep(self.cfg.cap_refresh).await,
            }
        }
    }

    /// Reader failover watch: the capability ring is the failure detector. Two consecutive empty
    /// resolves of `curator` (one refresh apart — split-brain guard) → re-run the election to promote.
    fn watch_and_promote(self: &Arc<Self>) {
        let me = Arc::clone(self);
        let h = tokio::spawn(async move {
            let mut tick = tokio::time::interval(me.cfg.cap_refresh);
            tick.set_missed_tick_behavior(tokio::time::MissedTickBehavior::Delay);
            loop {
                tick.tick().await;
                if !me.resolve_role("curator").is_empty() { continue; }
                tokio::time::sleep(me.cfg.cap_refresh).await;
                if !me.resolve_role("curator").is_empty() { continue; }
                tracing::warn!(group = %me.cfg.group, "wiki: curator evaporated — re-electing");
                me.run_election().await;
                return;
            }
        });
        self.tasks.lock().push(h);
    }

    // ── the single-writer apply ────────────────────────────────────────────────

    /// Drain every pending proposal and apply it to the store. Only the curator runs this. Proposals
    /// are **grouped by target section** so a same-section conflict reaches the [`Reconciler`] as one
    /// batch (the whole point of a single writer — no lost update, no CRDT). Idempotent: a batch
    /// re-drained after a crash reconciles to the same result (the append-merge skips contained edits).
    async fn drain_once(&self) {
        let prefix = format!("wiki/{}/proposal/", self.cfg.group);
        let mut groups: BTreeMap<(String, SectionId), SectionBatch> = BTreeMap::new();
        let mut pages: BTreeMap<String, Option<Page>> = BTreeMap::new();
        let mut created: std::collections::BTreeSet<(String, SectionId)> = Default::default();
        for (key, value) in self.agent.kv().scan_prefix(&prefix) {
            let Ok(mut p) = serde_json::from_slice::<WireProposal>(&value) else {
                let _ = self.agent.kv().delete(key); // undecodable → drop, don't wedge the queue
                continue;
            };
            if p.create {
                self.claim_new_section(&key, &mut p, &mut pages, &mut created);
            }
            let batch = groups.entry((p.page, p.section)).or_default();
            batch.keys.push(key);
            batch.edits.push(ProposalEdit { heading: p.heading, body: p.body, attributes: p.attributes, author: p.author });
        }
        let mut applied_pages: std::collections::BTreeSet<String> = Default::default();
        let mut authors: std::collections::BTreeSet<String> = Default::default();
        let mut proposals = 0usize;
        for ((page, section), batch) in groups {
            match self.apply_group(&page, &section, &batch.edits).await {
                Ok(()) => {
                    proposals += batch.edits.len();
                    authors.extend(batch.edits.iter().map(|e| e.author.clone()));
                    applied_pages.insert(page);
                    for key in batch.keys {
                        let _ = self.agent.kv().delete(key); // tombstone only after the store write landed
                    }
                }
                Err(e) => {
                    if let Some(findings) = e.as_gate_refusal() {
                        // The deployment's write gate refused this content (Phase 3). NOT a retry
                        // signal — the same content refuses again — so the proposals are dropped
                        // with the findings on record, and the queue never wedges on them.
                        self.gate_refusals.fetch_add(1, Ordering::Relaxed);
                        tracing::warn!(%page, section = %section, findings,
                            "wiki: apply refused by the write gate — proposals dropped");
                        for key in batch.keys {
                            let _ = self.agent.kv().delete(key);
                        }
                    } else if let WikiError::BadPath(path) = &e {
                        // The store refuses this page path or section id (ER41: a name its layout uses). Not a
                        // retry signal either — the same path refuses again — so the proposals are dropped.
                        self.path_refusals.fetch_add(1, Ordering::Relaxed);
                        tracing::warn!(%page, section = %section, path,
                            "wiki: apply refused, the store does not take this path — proposals dropped");
                        for key in batch.keys {
                            let _ = self.agent.kv().delete(key);
                        }
                    } else if let Some(reason) = e.as_authority_refused() {
                        // A1: this curator holds no present authority. The content is not at
                        // fault, so the proposals stay queued for a curator that does; and every
                        // later group would be refused the same way, so stop this round here.
                        tracing::warn!(%page, section = %section, reason,
                            "wiki: apply refused, no present authority — proposals left queued");
                        break;
                    }
                    // Any other error (contention, transient store trouble): leave the proposals
                    // queued — the next drain re-reads and re-reconciles (idempotent).
                }
            }
        }
        // Notify the projection sink AFTER the store writes + tombstones land — best-effort, and
        // deliberately not part of the apply's success (the store is the truth, the sink a derivation).
        if !applied_pages.is_empty() {
            if let Some(sink) = &self.change_sink {
                sink.round_applied(&crate::sink::AppliedRound {
                    group:     self.cfg.group.to_string(),
                    pages:     applied_pages.into_iter().collect(),
                    proposals,
                    authors:   authors.into_iter().collect(),
                });
            }
            // P6.3: make the round.s writes visible to other nodes. clones — best-effort; the
            // commits are local truth and the next round retries a failed publish. P6.6: publish
            // can be network I/O — blocking pool, not a tokio worker.
            let store = Arc::clone(&self.store);
            match tokio::task::spawn_blocking(move || store.publish()).await {
                Ok(Ok(())) => {}
                Ok(Err(e)) => tracing::warn!(group = %self.cfg.group, error = %e,
                    "wiki: publish failed (will retry next round)"),
                Err(join) => tracing::warn!(group = %self.cfg.group, error = %join,
                    "wiki: publish task failed"),
            }
        }
    }

    /// ER40's backstop, for a proposal that says it **creates** its section. Its id is in use when the page
    /// already holds it and the section does not hold this proposal — its body as whole paragraphs, its
    /// heading and its attributes (a proposal already applied and re-drained after a crash is not a collision), or when an earlier creation in this drain claimed it.
    /// Then the proposal moves to a fresh id derived from its own key, so a re-drain lands on the same one.
    /// Detection at the one writer: the proposer is not trusted to have minted a fresh id, only to have
    /// said it meant to create.
    fn claim_new_section(
        &self, key: &str, p: &mut WireProposal, pages: &mut BTreeMap<String, Option<Page>>,
        created: &mut std::collections::BTreeSet<(String, SectionId)>,
    ) {
        let page = pages.entry(p.page.clone()).or_insert_with(|| self.store.read(&p.page).ok().flatten());
        let on_page = page.as_ref().and_then(|pg| pg.sections.iter().find(|s| s.id == p.section));
        // Already applied means the section holds all of it: its body as whole paragraphs, its heading, and its
        // attributes (review round 1: a body alone — boilerplate such as "TBD" — let a colliding creation's heading
        // and attributes merge over the published section).
        let applied = |s: &Section| {
            crate::reconcile::holds_edit(&s.body, &p.body)
                && s.heading == p.heading
                && p.attributes.iter().all(|(k, v)| s.attributes.get(k) == Some(v))
        };
        let in_use = on_page.is_some_and(|s| !applied(s)) || created.contains(&(p.page.clone(), p.section.clone()));
        if in_use {
            let fresh = remint_section_id(&self.cfg.group, &p.page, key, &p.section);
            tracing::warn!(page = %p.page, taken = %p.section, fresh = %fresh,
                "wiki: a new section's id is already in use — stored under a fresh id");
            self.section_id_remints.fetch_add(1, Ordering::Relaxed);
            p.section = fresh;
        }
        created.insert((p.page.clone(), p.section.clone()));
    }

    /// Reconcile one section's batch of proposals against its current text and write it back with a
    /// **section-granular compare-and-swap** — the airtight write path. Two curators (a transient
    /// split-brain the ring hasn't reconciled yet) editing the same page no longer clobber each other:
    /// each section is an independent CAS slot, and a stale-based write is rejected ([`WikiError::Conflict`])
    /// so we re-read the committed state and re-reconcile. The reconcile is idempotent (the append-merge
    /// skips already-contained edits), so a retry never drops or double-applies a proposal. On exhausted
    /// retries we return `Err`, leaving the proposals un-tombstoned for the next drain — we never delete
    /// a proposal we did not land. The reconcile is [`DirectReconciler`] by default or the injected LLM
    /// curator.
    async fn apply_group(&self, page: &str, section: &SectionId, edits: &[ProposalEdit]) -> Result<(), WikiError> {
        const MAX_TRIES: usize = 8;
        for _ in 0..MAX_TRIES {
            let vp = self.store.read_versioned(page)?;
            let cur = vp.as_ref().and_then(|v| v.sections.get(section));
            let cur_section = cur.map(|(_, s)| s.clone());
            let cur_version = cur.map(|(v, _)| *v);
            let is_member = vp.as_ref().is_some_and(|v| v.order.contains(section));

            let merged = self.reconciler.reconcile(page, section, cur_section.as_ref(), edits).await;
            let sec = Section {
                id: section.clone(), heading: merged.heading, body: merged.body, attributes: merged.attributes,
            };

            let mut changed = false;
            // 1. Write the section body — but only if the reconcile actually changed it. An already-merged
            //    re-drain is a no-op here (idempotent) and just falls through to the membership check.
            if cur_section.as_ref() != Some(&sec) {
                match self.store.write_section(page, &sec, cur_version) {
                    Ok(_)                      => changed = true,
                    Err(WikiError::Conflict)   => continue, // another writer advanced this section — re-read
                    Err(e)                     => return Err(e),
                }
            }
            // 2. Splice a new section into the manifest order (a separate, page-level CAS — body edits do
            //    not touch the manifest). A concurrent membership change conflicts; we retry the whole
            //    apply, and the section write above is idempotent so the retry is safe.
            if !is_member {
                let (mut order, attrs, mver) = match &vp {
                    Some(v) => (v.order.clone(), v.attributes.clone(), Some(v.manifest_version)),
                    None    => (Vec::new(), BTreeMap::new(), None),
                };
                if !order.contains(section) { order.push(section.clone()); }
                match self.store.update_manifest(page, &order, &attrs, mver) {
                    Ok(_)                    => changed = true,
                    Err(WikiError::Conflict) => continue,
                    Err(e)                   => return Err(e),
                }
            }

            if changed {
                self.lint_dirty.store(true, Ordering::Release); // the corpus changed → re-lint next tick
            }
            return Ok(());
        }
        Err(WikiError::Conflict) // lost every attempt — leave the proposals queued for the next drain
    }
}

#[cfg(test)]
mod tests {
    #![allow(clippy::field_reassign_with_default)]
    use super::*;
    use std::sync::Weak;
    use mycelium::{GossipAgent, GossipConfig, NodeId};
    use crate::fs::FsStore;

    /// External review 2026-10-31, F1 (plan row R1): every kind this wiki serves (`wiki.{group}.{op}`) is mapped by
    /// the gateway's raw-route gate (`mycelium::companion_kind_scope`) to the scope the wiki's own routes require.
    /// The operations are read from this file's `"wiki.{}.op"` literals, not listed a second time; which verb is a
    /// read (`access`) is this test's own statement, matching the wiki's route table.
    #[test]
    fn every_served_operation_maps_to_the_wikis_own_scope() {
        let src = include_str!("agent.rs");
        let ops: std::collections::BTreeSet<&str> = src
            .match_indices("\"wiki.{}.")
            .filter_map(|(i, m)| { let rest = &src[i + m.len()..]; Some(&rest[..rest.find('"')?]) })
            .collect();
        assert!(ops.len() >= 2, "the scan found too few operations: {ops:?}");
        for op in ops {
            let kind = format!("wiki.council.{op}");
            let expected = if op == "access" { "wiki:read" } else { "wiki:write" };
            assert_eq!(mycelium::companion_kind_scope(&kind), Some(expected), "{kind}");
        }
    }

    fn free_port() -> u16 {
        std::net::TcpListener::bind("127.0.0.1:0").unwrap().local_addr().unwrap().port()
    }

    /// Canary for the 2026-07-03 resource finding: the curator's background loops hold `Arc<Self>`, so
    /// without `shutdown` the `Wiki` is a strong-ref cycle that never drops. After `shutdown` aborts the
    /// tasks, the last strong ref frees the `Wiki` — a `Weak` no longer upgrades. (Pre-fix this
    /// assertion failed: `upgrade()` stayed `Some` because the tasks pinned an `Arc<Self>` forever.)
    #[tokio::test]
    async fn shutdown_breaks_the_task_cycle_and_frees_the_wiki() {
        let dir = tempfile::tempdir().unwrap();
        let port = free_port();
        let mut cfg = GossipConfig::default();
        cfg.bind_port = port;
        let agent = Arc::new(GossipAgent::new(NodeId::new("127.0.0.1", port).unwrap(), cfg));
        agent.start().await.unwrap();
        let store = Arc::new(FsStore::open(dir.path(), "ops").unwrap());
        let wcfg = WikiConfig {
            group: "ops".into(), role: WikiRole::Curator,
            cap_refresh: Duration::from_millis(300), drain_interval: Duration::from_millis(100),
            lint_interval: Duration::from_millis(200),
        };
        let wiki = Wiki::new(Arc::clone(&agent), wcfg, store).await;
        let weak: Weak<Wiki<FsStore>> = Arc::downgrade(&wiki);
        // Let the curator's drain + lint loops actually start and capture their Arc<Self>.
        tokio::time::sleep(Duration::from_millis(150)).await;

        wiki.shutdown().await;
        drop(wiki);
        assert!(weak.upgrade().is_none(), "after shutdown the Wiki is reclaimed (task cycle broken)");

        agent.shutdown_with_timeout(Duration::from_secs(5)).await;
    }

    /// Run-32 scalability fix: the curator runs a whole-corpus lint pass only after a change — an idle
    /// wiki does no lint work. Asserts the pass counter stays flat while idle, then advances on a write.
    #[tokio::test]
    async fn curator_lints_only_after_a_change() {
        let dir = tempfile::tempdir().unwrap();
        let port = free_port();
        let mut cfg = GossipConfig::default();
        cfg.bind_port = port;
        let agent = Arc::new(GossipAgent::new(NodeId::new("127.0.0.1", port).unwrap(), cfg));
        agent.start().await.unwrap();
        let store = Arc::new(FsStore::open(dir.path(), "ops").unwrap());
        let wcfg = WikiConfig {
            group: "ops".into(), role: WikiRole::Curator,
            cap_refresh: Duration::from_millis(300), drain_interval: Duration::from_millis(80),
            lint_interval: Duration::from_millis(120),
        };
        let wiki = Wiki::new(Arc::clone(&agent), wcfg, store).await;

        // Baseline pass (constructed dirty=true → the first lint tick establishes it).
        for _ in 0..50 {
            if wiki.lint_pass_count() >= 1 { break; }
            tokio::time::sleep(Duration::from_millis(40)).await;
        }
        let baseline = wiki.lint_pass_count();
        assert!(baseline >= 1, "the curator ran a baseline lint");

        // Idle: several lint intervals with no writes → the counter must not advance.
        tokio::time::sleep(Duration::from_millis(500)).await;
        assert_eq!(wiki.lint_pass_count(), baseline, "an idle wiki runs no further lint passes");

        // A write re-arms the dirty flag → exactly the change triggers the next pass.
        let sid = wiki.new_section_id("p");
        wiki.propose("p", sid, "H", "body", BTreeMap::new());
        let mut advanced = false;
        for _ in 0..100 {
            if wiki.lint_pass_count() > baseline { advanced = true; break; }
            tokio::time::sleep(Duration::from_millis(40)).await;
        }
        assert!(advanced, "a write triggers exactly one further lint pass");

        wiki.shutdown().await;
        agent.shutdown_with_timeout(Duration::from_secs(5)).await;
    }

    // ── ER40: a minted section id, and a proposal key, are never reused ─────────────────────────────

    async fn local_agent() -> Arc<GossipAgent> {
        let port = mycelium::test_util::alloc_port();
        let mut cfg = GossipConfig::default();
        cfg.bind_port = port;
        let agent = Arc::new(GossipAgent::new(NodeId::new("127.0.0.1", port).unwrap(), cfg));
        agent.start().await.unwrap();
        agent
    }

    fn wcfg(role: WikiRole) -> WikiConfig {
        WikiConfig {
            group: "ops".into(), role,
            cap_refresh: Duration::from_millis(300), drain_interval: Duration::from_millis(50),
            lint_interval: Duration::from_secs(60),
        }
    }

    async fn drained(agent: &GossipAgent) {
        for _ in 0..200 {
            if agent.kv().scan_prefix("wiki/ops/proposal/").is_empty() { return; }
            tokio::time::sleep(Duration::from_millis(20)).await;
        }
        panic!("the curator never drained the queue");
    }

    /// R27 step 1: `new_section_id` read a counter only `propose` advanced, so drafts minted before any was submitted
    /// shared one id.
    #[tokio::test]
    async fn ids_minted_before_any_proposal_are_distinct() {
        let dir = tempfile::tempdir().unwrap();
        let agent = local_agent().await;
        let wiki = Wiki::new(Arc::clone(&agent), wcfg(WikiRole::Reader), Arc::new(FsStore::open(dir.path(), "ops").unwrap())).await;
        let ids: Vec<SectionId> = (0..3).map(|_| wiki.new_section_id("timetable")).collect();
        assert_ne!(ids[0], ids[1]);
        assert_ne!(ids[1], ids[2]);
        assert_ne!(ids[0], ids[2]);
        wiki.shutdown().await;
        agent.shutdown_with_timeout(Duration::from_secs(5)).await;
    }

    /// R27 step 2, the reviewer's history: three drafts minted, then submitted, land as three sections, each with its
    /// own heading and attribute.
    #[tokio::test]
    async fn three_drafts_minted_before_submission_land_as_three_sections() {
        let dir = tempfile::tempdir().unwrap();
        let agent = local_agent().await;
        let store = Arc::new(FsStore::open(dir.path(), "ops").unwrap());
        let wiki = Wiki::new(Arc::clone(&agent), wcfg(WikiRole::Curator), Arc::clone(&store)).await;
        let names = ["Atlas", "Beacon", "Coast"];
        let ids: Vec<SectionId> = names.iter().map(|_| wiki.new_section_id("p")).collect();
        for (id, n) in ids.iter().zip(names) {
            wiki.propose("p", id.clone(), n, format!("{n} text"), BTreeMap::from([("draft".to_string(), n.to_string())]));
        }
        drained(&agent).await;
        let page = store.read("p").unwrap().expect("the page");
        // The drain applies sections in id order, so the page's order is not the submission order.
        let mut headings: Vec<&str> = page.sections.iter().map(|s| s.heading.as_str()).collect();
        headings.sort();
        assert_eq!(headings, names, "three independent sections");
        for s in &page.sections {
            assert_eq!(s.body, format!("{} text", s.heading));
            assert_eq!(s.attributes["draft"], s.heading);
        }
        wiki.shutdown().await;
        agent.shutdown_with_timeout(Duration::from_secs(5)).await;
    }

    /// R27 step 3 and its sibling: a new `Wiki` handle on the same node (a restart, in the part of it that was per
    /// handle) re-minted its predecessor's first id, and its first proposal key (`{node}-0`) overwrote a proposal the
    /// predecessor left queued.
    #[tokio::test]
    async fn a_new_handle_on_the_same_node_reuses_no_id_and_no_proposal_key() {
        let dir = tempfile::tempdir().unwrap();
        let agent = local_agent().await;
        let store = Arc::new(FsStore::open(dir.path(), "ops").unwrap());
        // A reader: nothing drains, so the first handle's proposal stays queued.
        let first = Wiki::new(Arc::clone(&agent), wcfg(WikiRole::Reader), Arc::clone(&store)).await;
        let atlas = first.new_section_id("p");
        let k1 = first.propose("p", atlas.clone(), "Atlas", "atlas text", BTreeMap::new());
        first.shutdown().await;
        drop(first);

        let second = Wiki::new(Arc::clone(&agent), wcfg(WikiRole::Reader), Arc::clone(&store)).await;
        let beacon = second.new_section_id("p");
        assert_ne!(beacon, atlas, "a fresh id, not the predecessor's");
        let k2 = second.propose("p", beacon, "Beacon", "beacon text", BTreeMap::new());
        assert_ne!(k2, k1, "a fresh proposal key");
        let queued: WireProposal = serde_json::from_slice(&agent.kv().get(&k1).expect("still queued")).unwrap();
        assert_eq!(queued.heading, "Atlas", "the predecessor's queued proposal is not overwritten");
        second.shutdown().await;
        agent.shutdown_with_timeout(Duration::from_secs(5)).await;
    }

    /// The backstop for an id collision from any source (an older proposer, a clock that stepped back across a
    /// restart): a proposal that says it creates a section, for an id the page already holds with other text, is
    /// stored under a fresh id; it never merges over the published section's heading and attributes. Written as the
    /// raw wire record, so it also shows an older curator's reading (the field is ignored, and the edit merges).
    #[tokio::test]
    async fn a_create_proposal_for_an_id_in_use_is_reminted_not_merged() {
        let dir = tempfile::tempdir().unwrap();
        let agent = local_agent().await;
        let store = Arc::new(FsStore::open(dir.path(), "ops").unwrap());
        let wiki = Wiki::new(Arc::clone(&agent), wcfg(WikiRole::Curator), Arc::clone(&store)).await;
        let atlas = wiki.new_section_id("p");
        wiki.propose("p", atlas.clone(), "Atlas", "atlas text", BTreeMap::from([("draft".into(), "atlas".into())]));
        drained(&agent).await;

        let colliding = serde_json::json!({
            "page": "p", "section": atlas.as_ref(), "heading": "Beacon", "body": "beacon text",
            "attributes": {"draft": "beacon"}, "author": "old-node", "create": true,
        });
        let key = "wiki/ops/proposal/feed-1";
        let _ = agent.kv().set(key, serde_json::to_vec(&colliding).unwrap());
        drained(&agent).await;
        let page = store.read("p").unwrap().unwrap();
        assert_eq!(page.sections.len(), 2, "two sections: {page:?}");
        let a = page.sections.iter().find(|s| s.id == atlas).unwrap();
        assert_eq!((a.heading.as_str(), a.body.as_str(), a.attributes["draft"].as_str()), ("Atlas", "atlas text", "atlas"));
        let b = page.sections.iter().find(|s| s.id != atlas).unwrap();
        assert_eq!((b.heading.as_str(), b.body.as_str(), b.attributes["draft"].as_str()), ("Beacon", "beacon text", "beacon"));
        assert_eq!(wiki.section_id_remints(), 1);

        // A re-drain of the same proposal (a crash before its tombstone) lands on the same fresh id: no third section.
        let _ = agent.kv().set(key, serde_json::to_vec(&colliding).unwrap());
        drained(&agent).await;
        assert_eq!(store.read("p").unwrap().unwrap().sections.len(), 2, "the re-drain is idempotent");

        // A create proposal re-drained after it was applied is not a collision.
        let k = wiki.propose_new("p", "Coast", "coast text", BTreeMap::new()).1;
        drained(&agent).await;
        let coast = store.read("p").unwrap().unwrap().sections.iter().find(|s| s.heading == "Coast").unwrap().clone();
        let replay = serde_json::json!({
            "page": "p", "section": coast.id.as_ref(), "heading": "Coast", "body": "coast text",
            "attributes": {}, "author": "me", "create": true,
        });
        let _ = agent.kv().set(k, serde_json::to_vec(&replay).unwrap());
        drained(&agent).await;
        assert_eq!(store.read("p").unwrap().unwrap().sections.len(), 3, "an applied create re-drained adds nothing");
        assert_eq!(wiki.section_id_remints(), 2, "the first re-drain re-minted, the applied create did not");
        wiki.shutdown().await;
        agent.shutdown_with_timeout(Duration::from_secs(5)).await;
    }

    /// Compatibility control: a proposal in the format of an older proposer (key `{node}-{n}`, no `create`) is read
    /// and applied as before — an edit when its id is on the page.
    #[tokio::test]
    async fn an_older_proposers_record_is_still_applied() {
        let dir = tempfile::tempdir().unwrap();
        let agent = local_agent().await;
        let store = Arc::new(FsStore::open(dir.path(), "ops").unwrap());
        let wiki = Wiki::new(Arc::clone(&agent), wcfg(WikiRole::Curator), Arc::clone(&store)).await;
        let old = |heading: &str, body: &str| serde_json::to_vec(&serde_json::json!({
            "page": "p", "section": "s0123456789ab", "heading": heading, "body": body,
            "attributes": {}, "author": "old-node",
        })).unwrap();
        let _ = agent.kv().set("wiki/ops/proposal/feed-0", old("Atlas", "first"));
        drained(&agent).await;
        let _ = agent.kv().set("wiki/ops/proposal/feed-1", old("Atlas, revised", "second"));
        drained(&agent).await;
        let page = store.read("p").unwrap().unwrap();
        assert_eq!(page.sections.len(), 1, "an edit of the section its id names");
        assert_eq!(page.sections[0].heading, "Atlas, revised");
        assert_eq!(page.sections[0].body, "first\n\nsecond");
        wiki.shutdown().await;
        agent.shutdown_with_timeout(Duration::from_secs(5)).await;
    }

    /// ER41: a proposal for a page path the store refuses (`FsStore`: a `sec` component) is dropped, not retried at
    /// every drain for ever.
    #[tokio::test]
    async fn a_proposal_for_a_refused_page_path_is_dropped() {
        let dir = tempfile::tempdir().unwrap();
        let agent = local_agent().await;
        let store = Arc::new(FsStore::open(dir.path(), "ops").unwrap());
        let wiki = Wiki::new(Arc::clone(&agent), wcfg(WikiRole::Curator), Arc::clone(&store)).await;
        wiki.propose_new("regulators/sec/calendar", "Bulletin", "text", BTreeMap::new());
        drained(&agent).await;
        assert!(store.list_pages().unwrap().is_empty());
        assert_eq!(wiki.path_refusals(), 1, "counted, as gate refusals are");
        wiki.shutdown().await;
        agent.shutdown_with_timeout(Duration::from_secs(5)).await;
    }

    /// ER40 review round 1: a colliding creation whose body is already a paragraph of the published section (boilerplate
    /// such as "TBD") was judged "already applied", and its heading and attributes merged over the section. Applied now
    /// means the heading matches too and its attributes are already the section's.
    #[tokio::test]
    async fn a_colliding_create_with_a_contained_body_is_still_reminted() {
        let dir = tempfile::tempdir().unwrap();
        let agent = local_agent().await;
        let store = Arc::new(FsStore::open(dir.path(), "ops").unwrap());
        let wiki = Wiki::new(Arc::clone(&agent), wcfg(WikiRole::Curator), Arc::clone(&store)).await;
        let atlas = wiki.new_section_id("p");
        wiki.propose("p", atlas.clone(), "Atlas", "TBD", BTreeMap::from([("draft".into(), "atlas".into())]));
        drained(&agent).await;
        let colliding = serde_json::json!({
            "page": "p", "section": atlas.as_ref(), "heading": "Beacon", "body": "TBD",
            "attributes": {"draft": "beacon"}, "author": "n", "create": true,
        });
        let _ = agent.kv().set("wiki/ops/proposal/feed-9", serde_json::to_vec(&colliding).unwrap());
        drained(&agent).await;
        let page = store.read("p").unwrap().unwrap();
        assert_eq!(page.sections.len(), 2, "{page:?}");
        let a = page.sections.iter().find(|s| s.id == atlas).unwrap();
        assert_eq!((a.heading.as_str(), a.attributes["draft"].as_str()), ("Atlas", "atlas"));
        assert_eq!(wiki.section_id_remints(), 1);
        wiki.shutdown().await;
        agent.shutdown_with_timeout(Duration::from_secs(5)).await;
    }

    /// `propose_create`: the drafts path (mint, then submit later) can mark its proposal as a creation.
    #[tokio::test]
    async fn a_draft_minted_earlier_can_be_proposed_as_a_creation() {
        let dir = tempfile::tempdir().unwrap();
        let agent = local_agent().await;
        let wiki = Wiki::new(Arc::clone(&agent), wcfg(WikiRole::Reader), Arc::new(FsStore::open(dir.path(), "ops").unwrap())).await;
        let id = wiki.new_section_id("p");
        let key = wiki.propose_create("p", id.clone(), "Atlas", "text", BTreeMap::new());
        let queued: WireProposal = serde_json::from_slice(&agent.kv().get(&key).unwrap()).unwrap();
        assert!(queued.create && queued.section == id);
        let edit = wiki.propose("p", id, "Atlas", "more", BTreeMap::new());
        let queued: WireProposal = serde_json::from_slice(&agent.kv().get(&edit).unwrap()).unwrap();
        assert!(!queued.create, "a plain propose is not a creation");
        wiki.shutdown().await;
        agent.shutdown_with_timeout(Duration::from_secs(5)).await;
    }
}
