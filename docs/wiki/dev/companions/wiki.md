# mycelium-wiki — group-scoped, LLM-curated wiki (a store, not a service)

↑ [companions](companions.md) · siblings: [tuple-space](tuple-space.md) · [blackboard](blackboard.md)

The **durable, curated** third coordination primitive: where the tuple space routes by lane
**position** (transient) and the blackboard by content **predicate** (transient/competitive), the wiki
is the **compounding, re-read** slot — the long-term-memory sibling of the blackboard's working memory.
Build phases 1–5 shipped 2026-07-03, all CI-green (wiki job). Plan: `docs/plans/mycelium-wiki.md`;
design record `docs/design/wiki-concurrent-edit.md`.

## The load-bearing shape: control plane / data plane

The corpus is **not** in gossiped KV (KV floods every node unconditionally — group scope is
access/namespacing, never replication isolation; that invariant is what drove the pivot out of KV). It
lives in a **node-independent, pluggable store**. Two planes, each used the way the architecture
intends — and the worked example demonstrates both:

- **Data plane** (`WikiStore` trait + `FsStore` ref impl): the pluggable backing store, deliberately
  **Mycelium-agnostic**. `read`/`read_versioned`/`query`/`write_section`/`update_manifest`/`write_page`/
  `list_pages`/`location`. The concurrent write path is a **section-granular compare-and-swap**
  (`read_versioned` → reconcile → `write_section`/`update_manifest`, each keyed on the version read);
  `write_page` is a non-CAS full-replace convenience. No object is read torn; `read` is
  manifest-authoritative (a stray unreferenced section is invisible), but on `FsStore` it reads each
  member section at its newest version, so a page read is **not a snapshot across sections** — a
  multi-section write in progress or interrupted is read half-applied (decision D6, ER30; a
  revision-consistent read is not built). `GitStore` is atomic per commit — a whole `write_page` or
  `write_pages` — but a curator's multi-section edit is a commit per section, half-visible the same way. An identical rewrite publishes nothing. **Readers go direct to the store,
  in parallel — no node, no curator.** That node-independence is what makes the wiki a *store, not a
  service*.
- **Control plane** (feature `control-plane`, the Mycelium side): a single elected **curator**
  discovered on the capability ring, the single writer of record.

## Curator election + failover (the recallable role, not the coordinator trap)

`WikiRole` Auto/Curator/Reader. Election mirrors the blackboard's: advertise
`wiki.{group}.candidate` → settle → **lowest candidate id** self-elects `wiki.{group}.curator`, else
become a reader that watches. **Ring-failover:** two consecutive empty `curator` resolves (one refresh
apart — split-brain guard) → re-elect. Because the store is node-independent, **failover transfers
nothing**: a promoted curator resumes against the *same* store and re-drains the *same* proposals. The
litmus: *if the curator vanishes, the wiki stays readable and a new curator self-elects.*

**Step-down (split-brain reconciliation, PR #127):** the election settles on a *fixed* window
(`(cap_refresh*2).max(2s)`), so a lost gossip race can leave two nodes self-elected — both writing the
shared store, with no recovery (this flaked `tests/failover.rs::curator_elects_…` once in CI). A curator
**sentinel** now applies *lowest-id-wins continuously*, not just at election: a curator that sees a
lower-id peer curator **resigns** — stops *just* its own drain/lint/broker loops (held in a separate
`curator_tasks` list so the sentinel that triggered it survives), retracts the ad, and returns to the
reader watch. Deterministic: the lowest stays, every other steps down; self-healing. Canary:
`tests/failover.rs::dual_curators_reconcile_to_a_single_writer` (fails at 30 s without the sentinel).

**Lifecycle (learned the hard way — analysis Run 32):** the curator's background loops (drain / lint /
election / watch) each hold an `Arc<Self>` and loop unconditionally, and they use raw `tokio::spawn`
(not the agent's tracked `spawn_task`, so agent shutdown does **not** reap them). Call **`Wiki::shutdown`**
to reclaim a wiki — it aborts the tasks (releasing their `Arc<Self>`, breaking the strong-ref cycle) and
retracts the cap ads. Mirrors `Blackboard::shutdown`; without it a discarded `Wiki` leaks its tasks until
the runtime ends. Canary: `agent::tests::shutdown_breaks_the_task_cycle_and_frees_the_wiki`.

## The access broker (membership-gated store grant)

`Wiki::request_store_access` is a **one-time** handshake: an agent RPCs the curator, which — if its
`Membership` gate (`Open` | `Allowlist`, set on the `CuratorBrain`) permits the requester's
transport-authenticated node id — replies with a `StoreGrant` (the store `location`; a real object-store
adapter would add a scoped credential). After the grant the agent opens the store and reads **directly**,
so the broker is **not on the read path** — node-independence holds. RPC (not KV) so a grant/credential
goes point-to-point, never floods the cluster. The curator self-grants; `AccessError::{NoCurator,Denied}`
on the retry/deny paths. Cross-node `tests/access.rs`: an allowlisted reader is granted its store's
location; one outside the allowlist is denied.

## The write path: propose → drain → reconcile → apply

- **Evaporating proposal queue:** any agent (any role) `propose`s → an evaporating
  `wiki/{group}/proposal/{id}` KV entry. Coordinator-free. **Fresh ids and keys (ER40, 2026-11-29):** a section id
  and a proposal key (`{node_hash:x}-{hlc:x}-{seq}`) are minted from the node's HLC, ticked, plus a per-handle
  sequence — they used to come from a counter only `propose` advanced and that restarted per handle, so drafts
  minted together, concurrent gateway/MCP creations and a restarted node shared an id (the curator merged them over
  one published section's heading and attributes) and a restarted node's first key overwrote a queued proposal.
  `propose_new` (and both routes, when no section is given) marks the proposal `create: true` — additive on the wire,
  ignored by an older curator — and the curator stores a creation whose id the page already holds with other content (body, heading or attributes)
  under an id derived from the proposal key (`section_id_remints`), so a re-drain lands on the same one.
- **Single-writer apply:** only the curator drains, **grouping proposals by target section** so a
  same-section conflict reaches the reconcile as *one* batch — no CRDT. Tombstones the proposal only
  after the store write lands.
- **CAS-airtight, not single-writer-*assuming* (2026-07-13):** the apply is a **section-granular
  compare-and-swap**, so **no lost update even during a dual-curator blip** — not merely as the
  single-writer dividend. The old whole-page `write_page` let two transient curators editing *different
  sections of one page* clobber each other (B's full-page snapshot reverting A's section, proposal
  already tombstoned → unrecoverable). Now each section is an independent CAS slot: a stale-based write
  returns `WikiError::Conflict`, the curator re-reads + re-reconciles, and different sections don't
  contend. `FsStore` implements the CAS with immutable versioned objects published by atomic `hard_link`
  (no lock files → **no stale-lock deadlock**); an object store's conditional `PUT`/`If-Match` would be the
  same contract (no `S3Store` is built). The ring's eventual-single *election* is now liveness/efficiency, **not** a correctness
  dependency — a partition running two curators is safe (that is what keeps the write path
  coordinator-free, no distributed lock).
- **The store CAS is at-least-once/never-lose, *not* store-level exactly-once** — the important nuance a
  concurrency stress test (`concurrent_idempotent_appends_deliver_every_edit_exactly_once`) surfaced. A
  version can be consumed by a follower and then re-applied on the original writer's retry, so a
  `Conflict` caller may apply an edit more than once; nothing is ever *lost*. Exactly-once **effect**
  comes from the reconcile being **idempotent** (the append-merge skips an already-contained body) —
  the *same* at-least-once + idempotent-merge = exactly-once-effect contract the tuple space and
  blackboard use (`docs/design/exactly-once-effect.md`). Bounded disk (old versions GC'd) is why the
  store cannot promise exactly-once at its own layer. Regression gates (`fs/tests.rs`):
  `concurrent_curators_editing_different_sections_dont_clobber`, `same_section_stale_write_is_rejected_not_silently_lost`,
  `manifest_membership_is_compare_and_swap`, `a_stale_write_into_a_gc_gap_is_rejected_not_shadowed`,
  and the multithreaded `concurrent_idempotent_appends_deliver_every_edit_exactly_once` +
  `many_threads_editing_different_sections_all_survive`.
- **Reconcile** (`Reconciler`, dyn-safe `#[async_trait]`): `DirectReconciler` (default, no LLM) is a
  **lossless append-merge** that skips an already-contained body → **idempotent**, so crash-mid-drain
  re-drains to the same result. "Contained" is **by whole paragraph** (ER42, 2026-11-29: a substring test
  dropped a proposal quoted inside an earlier one, and the trim lost a code block's first indent). `LlmReconciler` (feature `llm`) is a real **3-way merge** over
  `mycelium::LlmBackend` — the LLM curates the **prose**, heading + attributes merge **structurally**
  (code-controlled; the model never invents join keys). Backend error → append-merge fallback (an LLM
  outage degrades curation, never a write). Injected via `CuratorBrain`.

## The lint loop (the group function — detection, not prevention)

Only the curator lints (one lint of record); findings are **advisory** (`Wiki::last_lint()` + warn
log), never auto-applied. It is **change-driven** (Run-32 scalability fix): a whole-corpus pass runs
only when the store changed since the last one (a `lint_dirty` flag set by `apply_group`), so an idle
wiki does zero lint work — cost is proportional to change, not to elapsed time. `lint_pass_count()`
exposes how many passes have run. `structural_lint` (always-on, deterministic):
dead cross-links (`[[page]]` / `[[page#section]]`) + empty sections, pure over the pages. `SemanticLinter`
(feature `llm`, `LlmSemanticLinter`): cross-section self-consistency (the UC1 org-twin must not assert
contradictory facts).

## MCP tools + the worked example

- **MCP tools** (`Wiki::register_mcp_tools` → `WikiMcpTools` guard): `wiki.read` / `wiki.query` (served
  direct from the store on the calling node) + `wiki.propose` (enqueues). Over Mycelium's **existing**
  MCP invoke path — schema to `tools/{name}/{node}` for discovery. Public API only; no core fork — the
  mesh-native surface for agents already on the mesh.
- **HTTP gateway** (feature `gateway`, `Wiki::http_router`): `POST /gateway/wiki/{read,query,propose,ingest}`
  mounted via `GossipAgent::with_http_routes` — the JSON edge for **non-mesh** callers, spoken by the
  Python (`mycelium.wiki.Wiki`) + TypeScript (`mycelium-ts` `Wiki`) clients. `query` is
  POST-with-predicate (a GET can't carry an attribute map — the blackboard's read precedent).
  `tests/gateway.rs` drives propose → curator-apply → read/query over HTTP.
- **Worked example** (`examples/wiki_chat.rs`): **one template, both use cases** — import documents
  then chat grounded in the wiki. `import` = writer (control plane); `ask`/`chat` = reader (data plane,
  no node). Retrieval is keyword-overlap over the exact curated text (RAG's similarity is the separate
  background layer). Corpora `examples/corpus/{council,org-twin}` = UC2 / UC1.

## Composition

Joined to **Postgres** (typed metrics/structure) + **RAG** (background) by a **shared id namespace**;
`attributes` on a section are **join keys + scope tags**, not computational facets. The wiki is the
*specific / authoritative / maintained-meaning* layer — not a replacement for either.

## Change sinks — git as a projection, never the substrate (2026-08-15)

A `ChangeSink` on the `CuratorBrain` is notified after each applied drain round — **best-effort,
never load-bearing** (a sink failure can neither fail nor delay an apply; the store stays the truth).
The shipped **`GitMirror`** (feature `git-mirror`, zero added deps — the `git` CLI) renders touched
pages as **pure markdown** (no CAS tokens; versioning is git's ancestry) into a worktree, **one
commit per round** with proposal provenance, and optionally pushes to an operator remote —
**`EgressPolicy`-gated fail-closed** (WS3), with a post-push `ls-remote` **divergence tripwire**
(detection, not prevention). Contention discipline: `try_lock`-and-skip (snapshots are idempotent;
the next round heals), so the sink never blocks the drain loop; pushes run on a background thread
behind an in-flight guard. `rebuild()` regenerates the whole mirror from the record — also the second
step of the **erasure** procedure (erase in the record, delete the mirror, rebuild a fresh history).
**Why not a `GitStore: WikiStore`:** a branch ref is a global sequencer (the store contract promises
independent per-section CAS slots), git history forfeits erasability, and a push remote is an
unpoliced egress path — the rejected variant is retained behind an eligibility envelope (E1–E4) in
the design record [`docs/design/wiki-git-store.md`](../../../design/wiki-git-store.md).
**The envelope has its first satisfying deployment (2026-08-15):** the Transparency Platform's
council-wiki (git-as-truth, per-council write domains, public record) — the adoption design is
[`transparency-council-substrate.md`](../../../design/transparency-council-substrate.md):
mycelium-wiki as the control plane over a `GitStore`, **group = council** curators as
the single writers for *both* agent edits and the distributed pipeline's serial write phase, compute
fanned out via tuple-space leases with an S3 claim-check ingest (payloads never in KV). There,
`GitMirror` is unused (git is truth — nothing to mirror); it remains the answer for store-as-truth
deployments.

**`GitStore` (feature `git-store`, Phase 1 — built 2026-08-15).** The git-as-truth `WikiStore`,
legitimate *only inside the envelope*: one page = one real markdown file
(`{subdir}/{page}.md`, front-matter manifest + marker-delimited sections with visible headings,
**byte-exact body round-trip**); **CAS tokens are content hashes that never appear in the
document** (equality-only — and exactly what a merge-based writer needs: conflict ⟺ the reconcile
base is no longer the committed content), which also preserves per-section CAS independence inside
the single file; writes are plumbing against a **private temporary index** landed by an atomic
`update-ref <new> <old>` (a true branch-head CAS — the user's staging is never touched, and each
commit carries only the written path, so the scoped-commit discipline is the mechanism, not a
rule); reads are **at HEAD, never the working tree**; zero added dependencies. Pure data plane
(no `mycelium` dep) — the curator slots straight over it, proven by the
`git_store_curator` end-to-end.

**Phases 2–6 (built 2026-08-15/16; measurements + four gate-found defects recorded in the
[hardening plan](../../../plans/council-substrate-hardening.md)):**
`GitStoreConfig::for_group` (group-per-council: one repo, one store per group, scoped commits by
mechanism) · `validate_cmd` (the pre-commit **write gate**: a deployment command over the candidate
files — batch-atomic refusal with findings; the curator drops refused proposals,
`Wiki::gate_refusals()`) · **bulk ingest** (`IngestBatch`/`BatchSource`/`apply_batch` +
`Wiki::submit_batch` RPC + `POST /gateway/wiki/ingest` and `ingest` verbs on both SDKs — the
claim-check reference travels, never the payload; byte-identical to a serial writer; resubmit is a
no-op; **a batch = one meeting** is the sizing contract) · `WikiStore::write_pages` (one commit per
batch — the per-meeting boundary commit) · `refresh`/`publish` (**failover**: pull-on-promote — a
curator that cannot refresh never serves — and push-per-round with a worktree-free subtree-splice
merge — the scope's changes since the common ancestor, removals included; the subtree laid in whole only for
unrelated roots (ER39, 2026-11-29: an overlay can only add, and brought an erased page back; review round 1: clearing
the subtree removed a same-scope successor's new pages) — + divergence tripwire; the ≤1-round un-published-tail residual is tested, not hidden) ·
the persistent `cat-file --batch` read child (**measured 330 ms / 600-page query**) · jittered
exponential backoff (**measured ten-council run: 5.5/3.0 batches/s, zero spurious failures**) ·
the pluggable **`PageFormat`** codec (a deployment's own entity format plugs in — proven end-to-end
with a custom codec; FTT's `CouncilWikiFormat` is theirs, gated by their conformance test).
Deployment architecture: [`transparency-council-substrate.md`](../../../design/transparency-council-substrate.md).

**The erase verb (post-v2.4.0, 2026-08-16).** `WikiStore::remove_page(page, label) -> bool`
(default **fails closed** — a store that hasn't implemented erasure must never silently pretend it
did), with the curator-authorized entry `Wiki::erase_page` (curator-local by design: not a mesh
RPC, not a gateway route — erasure authorization must not ride an open surface). Semantics are
each store's **honest ceiling**: `FsStore` deletes the object bytes (strict, error-propagating —
unlike GC — and manifest-first so the page disappears before its bodies; nested sub-pages
survive, including one an older store let a page path nest inside `sec/` — ER41, 2026-11-29: the erase had
`remove_dir_all`ed `sec/`, and a write now refuses a `sec` or object-shaped component and a section id `manifest`); `GitStore` commits a **redaction at tip** (`0 <null-sha>` index-info splice through the
same private-index CAS path) — history retains the content *by design*, which is the E1 envelope
restated as an API doc. The change sink is deliberately **not** notified: a tip-removal commit in
a mirror would misrepresent erasure; the projection step stays delete-the-mirror + `rebuild()`
([data-erasure runbook](../../../operations/data-erasure.md)). Closes the gap found in the
2026-08-16 Novus-i2 assessment: the store-as-truth erasure story was architecturally right but had
no store-level verb — "erase in the store" meant reaching around the trait.

## The mandate fence — authority checked inside the store's own transaction (v3 item 5, 2026-09-17/18)

`mycelium-wiki/src/mandate_fence.rs`, wired into `git_store.rs`; record `docs/design/scoped-mandates.md` §5,
§7.2. The curator's write entitlement used to be an `is_curator: AtomicBool` — an inference, and the thing item
5 indicts: **CAS is not authorization.** The store's section/manifest CAS defeats stale *content*; a former
curator who re-reads fresh content passes it. So every canonical mutation now checks the current mandate **in
the same atomic step** as the content:

- **Locally**, `update_ref_stdin` emits one `update-ref --stdin` transaction — `start` / `verify
  refs/mycelium/mandate/{group} <expected>` / `update` / `prepare` / `commit` — so the mandate check is part of
  the content commit, not an earlier read. Two separately successful CAS operations can never interleave.
- **On the shared remote**, `push_args` adds `--atomic` and `--force-with-lease=refs/mycelium/mandate/{group}:<expected>`
  on **every** push, including content-only ones, so the check rides the same remote ref transaction. A remote that
  does not honour atomic pushes is not a strict-profile remote; the write is refused, never downgraded.
- A stale mandate is `MandateSuperseded`, **never `Conflict`** — `Conflict` is the retry loop's input, and the
  loop would launder a revocation (`src/mandate.rs`).
- **`FsStore` is out of scope for the strict profile**: its mutator `Mutex` serialises one process, not several.
  Declared, not implied.

**"Every mutation path protected" is a gate, not a sentence.** `GitStore` funnels content writes through one
chokepoint (`commit_files`), which is what makes it true; `scripts/check-wiki-mutation-fence.sh` (`make check`,
CI) is what makes it *stay* true — a new `update-ref` site without a fence fails, and so does a lost fence site.
**Two sites are named exempt** (§7.2): `refresh`, which adopts the already-fenced remote head; and `publish`'s
splice retry, which moves the **local** ref without re-verifying — the push is fenced so the remote is
protected, but a revocation landing mid-retry is observed locally only when the push fails. **Untested:** the
remote's pre-receive hook. Ledger: [history](../history.md) → *item 5*.

## Gates

`cargo test -p mycelium-wiki` (data plane) · `--features control-plane` (curator + `tests/failover.rs`)
· `--features llm` (reconcile + semantic-lint wiring, EchoBackend) · `--features gateway`
(`tests/gateway.rs` — the `/gateway/wiki/*` lifecycle) · `--features git-mirror` (`tests/git_mirror.rs`
— one commit per round, pure documents, history retained, egress fail-closed, sink-failure isolation,
rebuild, the drain→sink wiring) · `--features git-store,control-plane` (`tests/git_store.rs` — the
FsStore contract mirrored onto the git-as-truth store, 20 tests + the two-instance ref-CAS race;
`tests/git_store_curator.rs` — curator→scoped-commits, two-council isolation, failover via the
shared remote, gate-refusal drop) · `tests/work_distribution.rs` (tuple-space leases × idempotent
ingest = exactly-once through worker death) · the gateway suite includes the `/gateway/wiki/ingest`
edge · `tests/access.rs` (the membership-gated broker, under
`control-plane`) · `./mycelium-wiki/ci_smoke.sh` (the worked example, Docker-free) · clippy
`--features control-plane|llm|gateway|git-mirror --all-targets -D warnings`. Wired as the CI **Wiki**
job. **Only open remainder (additive):** the disconnected KV-native section-CRDT variant for the
no-external-store case (design record `docs/design/wiki-concurrent-edit.md`).
