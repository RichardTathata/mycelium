//! # mycelium-wiki — a group-scoped, LLM-curated wiki (coordination layer / data plane)
//!
//! The **maintained-meaning / authoritative-specific** knowledge canon for a group of agents — the
//! durable, curated sibling of the tuple space's ephemeral pull and the blackboard's competitive
//! claim. It **composes** with an external metrics/structure store (Postgres) and RAG (background),
//! joined by a shared id namespace — it is the *specific/authoritative* layer, not a replacement for
//! either.
//!
//! **Architecture (coordination layer / data plane).** The corpus is **not** in gossiped KV. It lives in a
//! **node-independent, pluggable store** (a shared filesystem dir / S3 bucket / doc store — see the
//! [`WikiStore`] trait). A group node runs a **curator** service that serialises writes (single writer
//! of record, so concurrent same-section edits need no CRDT), runs the LLM ingest/lint, and **brokers
//! access** (store location + a scoped read grant → group membership is the gate); group agents
//! **read the store directly, in parallel**. Mycelium is the coordination layer — curator election +
//! ring-failover, the store-location advertisement, the small evaporating proposal queue in KV, and
//! the MCP tool — never the storage. This is the wiki pattern's native shape (files + an LLM curator +
//! direct reads, as Mycelium's own `docs/wiki/` works). Plan + design:
//! `docs/plans/mycelium-wiki.md`, `docs/design/wiki-concurrent-edit.md`.
//!
//! ## Phase 1 (this release) — the data plane
//!
//! The pluggable backing store, deliberately **Mycelium-agnostic** (the store is plain infrastructure;
//! the coordination layer arrives in Phase 2 behind the `control-plane` feature):
//! - the [`WikiStore`] trait — `read` / `read_versioned` / `query` / `write_section` / `update_manifest`
//!   / `write_page` / `list_pages` / `location`. The concurrent write path is a **section-granular
//!   compare-and-swap** (`read_versioned` → reconcile → `write_section` / `update_manifest`): airtight
//!   under two writers without a distributed lock. `write_page` is a non-CAS full-replace convenience;
//! - the record model — [`Section`] (heading + body + join-key/scope [`Section::attributes`]),
//!   [`Manifest`] (order, written last), [`Page`], [`Predicate`] (structured attribute filter, not
//!   similarity search), and stable opaque [`mint_section_id`];
//! - [`FsStore`] — a filesystem-directory reference implementation (immutable versioned objects,
//!   atomic hard-link CAS publish, manifest-authoritative reads). An `S3Store` would be a parallel impl
//!   (its conditional `PUT`/`If-Match` is the same CAS contract); none is built.

#![deny(unsafe_code)]

mod model;
mod store;
mod fs;
mod ingest;
#[cfg(feature = "git-store")]
mod git_store;
// The mandate fence (v3 item 5 — `docs/design/scoped-mandates.md` §5): one ref transaction,
// one remote transaction. A plain comment: an outer `///` beside the module's own `//!` docs makes rustdoc
// resolve the module's links from here.
#[cfg(feature = "git-store")]
pub mod mandate_fence;
/// A1 for the wiki store: Mycelium's `ExecutionGate` as the store's `WriteAuthority`.
#[cfg(feature = "execution-authority")]
mod execution;
#[cfg(feature = "control-plane")]
mod agent;
#[cfg(feature = "control-plane")]
mod reconcile;
#[cfg(feature = "control-plane")]
mod lint;
#[cfg(feature = "control-plane")]
mod mcp;
#[cfg(feature = "control-plane")]
mod broker;
#[cfg(feature = "control-plane")]
mod sink;
#[cfg(feature = "gateway")]
mod http;

pub use model::{
    mint_section_id, Manifest, Page, Predicate, Section, SectionId, SectionRef, WikiError,
};
pub use store::{PageWrite, WikiStore, WriteAuthority};
pub use fs::FsStore;
/// **Bulk ingest** — the claim-check path (council-substrate Phase 4): workers stage an
/// `IngestBatch` in a bulk store and submit only a *reference*; the curator fetches from its
/// `BatchSource` and applies deterministically (`apply_batch`). `FsBatchSource` is the reference
/// impl standing in for the deployment S3 source.
pub use ingest::{apply_batch, BatchSource, FsBatchSource, IngestBatch, IngestPage, IngestSummary};
/// The **git-as-truth** store (feature `git-store`): pages are markdown files in a git checkout,
/// every write is a commit behind an atomic ref CAS. Built only for deployments inside the
/// E1-E4 eligibility envelope of `docs/design/wiki-git-store.md` -- see
/// `docs/design/transparency-council-substrate.md` for the first (council-wiki).
#[cfg(feature = "git-store")]
pub use git_store::{GitStore, GitStoreConfig, MyceliumFormat, PageFormat};

/// **Authority at execution** for the git store (Boundary H item A1): every commit attempt and every
/// push attempt re-checks the curator's mandate window, epoch and revocation standing at that
/// moment. Configure via `GitStoreConfig::authority`. Feature `execution-authority` (it needs
/// Mycelium's `tls`, where the mandate and signature code lives).
#[cfg(feature = "execution-authority")]
pub use execution::{ExecutionGateAuthority, WIKI_WRITE};

/// The Mycelium **coordination layer** (Phase 2) — the curator role, election + ring-failover, the
/// evaporating proposal queue, and the single-writer apply. Behind the `control-plane` feature so the
/// data plane above stays Mycelium-agnostic.
#[cfg(feature = "control-plane")]
pub use agent::{CuratorBrain, IngestError, Wiki, WikiConfig, WikiRole};

/// The curator's **reconcile** (Phase 3) — how a batch of same-section proposals is merged. The
/// default [`DirectReconciler`] is a lossless no-LLM append-merge; [`LlmReconciler`] (feature `llm`) is
/// a real 3-way merge over a `mycelium::LlmBackend`. Inject via [`CuratorBrain`].
#[cfg(feature = "control-plane")]
pub use reconcile::{DirectReconciler, ProposalEdit, Reconciled, Reconciler};
#[cfg(feature = "llm")]
pub use reconcile::LlmReconciler;

/// The curator's periodic **lint** (Phase 3) — the group-function health check. [`structural_lint`] is
/// always-on and deterministic (dead cross-links, empty sections); [`SemanticLinter`] is the optional
/// LLM self-consistency pass ([`LlmSemanticLinter`] under feature `llm`). Read via [`Wiki::last_lint`].
#[cfg(feature = "control-plane")]
pub use lint::{structural_lint, LintFinding, LintKind, LintReport, SemanticLinter};
#[cfg(feature = "llm")]
pub use lint::LlmSemanticLinter;

/// The wiki as **MCP tools** (Phase 4) — [`Wiki::register_mcp_tools`] publishes `wiki.read` /
/// `wiki.propose` / `wiki.query` so fleet agents reach the group wiki over Mycelium's standard MCP
/// invoke path. Hold the returned [`WikiMcpTools`] guard for the tools' lifetime.
#[cfg(feature = "control-plane")]
pub use mcp::WikiMcpTools;

/// The **access broker** (Phase 2 remainder) — the curator's membership gate on store access.
/// [`Membership`] (set on [`CuratorBrain`]) decides who [`Wiki::request_store_access`] grants a
/// [`StoreGrant`] to; a one-time handshake, then reads go direct. [`AccessError`] on the deny/failure path.
#[cfg(feature = "control-plane")]
pub use broker::{AccessError, Membership, StoreGrant};

/// **Change sinks** — best-effort downstream *projections* of the curator's applied rounds, never
/// load-bearing (the store is the truth). [`GitMirror`] (feature `git-mirror`) renders the corpus
/// into a git repo — reviewable one-commit-per-round history with an [`EgressPolicy`]-gated,
/// tripwired optional push. Why a projection and not a `GitStore` backing store:
/// `docs/design/wiki-git-store.md`.
///
/// [`EgressPolicy`]: mycelium::EgressPolicy
#[cfg(feature = "control-plane")]
pub use sink::{AppliedRound, ChangeSink};
#[cfg(feature = "git-mirror")]
pub use sink::{GitMirror, GitMirrorConfig};
