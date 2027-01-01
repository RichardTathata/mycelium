# The wiki substrate

## What it is

`mycelium-wiki` is a group-scoped, curated wiki for agents: the durable canon a group maintains, beside the tuple
space's ephemeral pull and the blackboard's competitive claim. The corpus is not in gossiped KV. It lives in a
pluggable store — a shared directory (`FsStore`) or a git checkout where every write is a commit (`GitStore`) — and
agents read it directly, in parallel. Writes go through one elected curator per group: agents
propose edits into a small evaporating queue in KV, and the curator applies them with a section-level compare-and-swap,
reconciling a same-section conflict with a model when `llm` is on and by a lossless append-merge when it is not.
Mycelium is the coordination layer: the curator's election and failover, the store's location, access brokering and
an MCP tool — never the storage.

## When to use it, and when not

- **Use it when** a group of agents should keep one curated body of knowledge, edited concurrently, with one writer of
  record and a reviewable history.
- **Not when** the store is on one node's local disk: failover moves nothing, so the corpus goes with that node; and not
  when you need attributable, competing statements resolved by policy, which is the [knowledge layer](knowledge-layer.md).

## Turn it on

This feature is turned on in code, from the `mycelium-wiki` crate. With no feature it is the data plane only — the
`WikiStore` trait and `FsStore`, Mycelium-agnostic. `control-plane` adds the curator, its election, the proposal queue,
access brokering and the MCP tool; `llm` the model reconciler and linter; `gateway` the HTTP routes; `git-store` the
git-as-truth store; `git-mirror` a git projection of the store; `execution-authority` a curator mandate re-checked at
every commit.

- [`Wiki::new`](../../mycelium-wiki/src/agent.rs) with a `WikiConfig` (`control-plane`): the group, the `role`
  (`Auto`, `Curator` or `Reader`), `cap_refresh` (2 s), and a store.
- [`FsStore`](../../mycelium-wiki/src/fs.rs) or [`GitStore::open`](../../mycelium-wiki/src/git_store.rs)
  (`git-store`): put the store where it outlives any node.
- [`GitMirror`](../../mycelium-wiki/src/sink.rs) (`git-mirror`): a best-effort projection, one commit per applied round;
  its push is checked against its own `GitMirrorConfig.egress`, not the node's list, and that is unset by default —
  set it, or a non-local remote is not restricted.
- [`ExecutionGateAuthority`](../../mycelium-wiki/src/execution.rs) (`execution-authority`), passed to the store as its
  authority — `GitStoreConfig.authority`, or [`FsStore::with_authority`](../../mycelium-wiki/src/fs.rs): every commit
  and push then re-checks the curator's mandate window, epoch and revocation standing. Built and not passed, it checks
  nothing.
- The routes `/gateway/wiki/read` and `query` under `wiki:read`, `propose` and the bulk `ingest` under `wiki:write`
  (`gateway`, mounted with `with_http_routes`). Scopes are checked only where the node is built with
  `compliance`: the crate depends on `mycelium` without default features, so the scope wall is your build's, and
  without it any valid bearer reaches the routes ([what-is-proven](../operations/what-is-proven.md#companion-s-rpc-kind-needs-family)).
- `curator_elects_applies_and_fails_over_against_the_same_store`, in
  [`mycelium-wiki/tests/failover.rs`](../../mycelium-wiki/tests/failover.rs).

## See it work

[Ask the council what it decided, and get the decision](../examples/wiki-chat.md) shows it as a moving diagram
and walks through the code of [`wiki_chat`](../../examples/README.md#the-capability-matrix): documents are proposed, a
curator writes them, and a question is answered from them. CI runs it. [`curator_handover`](../../examples/README.md#the-capability-matrix), also in CI, lets a
curator write after the appointment has moved: the write is refused and leaves nothing behind
([Hand over a job, and refuse the one who had it](../examples/curator-handover.md)). [`wiki_council_viz`](../../examples/README.md#the-capability-matrix) is the browser view.

## What it guarantees, and what it does not

- No guarantee or rule id of its own; with `execution-authority` a write is decided by the same mandate fence as any
  [mandate](mandates.md).
- **A page read is not a snapshot across sections** (decision D6 of the
  engineering review of 2026-11-26): on `FsStore` the manifest names section ids, not versions,
  so a read returns each section at its newest committed version, and a multi-section write in progress — or one that
  failed partway — can be read half-applied. A section being added is not seen before its manifest commits.
  `GitStore` reads one commit, and is atomic per commit: a whole page for `write_page`, a whole batch for
  `write_pages`, but one section for a curator's `write_section` — a multi-section proposal round is one commit per
  section, plus `update_manifest`, so it too can be read half-applied. An identical rewrite publishes nothing on
  either store.
- **The append-merge drops nothing a proposer wrote** (engineering review ER42): a proposal is skipped only when the
  section already holds it as a run of whole paragraphs (a re-drain; trailing whitespace and `\r\n` line ends are
  not compared, a Markdown hard break is), not when its text occurs inside the body — a
  statement quoted in an earlier notice, or "Open." inside a longer sentence, had been dropped while the drain reported
  it applied, on the LLM reconciler's fallback too. The stored text loses only its surrounding blank lines: a first
  line's indentation (a Markdown code block) is kept.
- **A new section's id is fresh** (engineering review ER40): `Wiki::new_section_id` mints from the node's HLC and a
  per-handle sequence, so drafts minted before any is submitted, concurrent `propose` requests with no `section`, and
  a node restarted with its identity get distinct ids; proposal keys are minted the same way, so a restart does not
  overwrite a proposal still queued. `Wiki::propose_new` — and both routes when `section` is omitted — and `Wiki::propose_create` (for an id minted
  earlier) mark the proposal as a creation (`create: true`, an additive wire field an older curator ignores); a curator that finds the
  id already on the page, holding other content (body, heading or attributes), stores it under a fresh id derived from the proposal key and counts it
  (`section_id_remints`), and never merges a creation over a published section. The id the route returned then names
  the other section; an edit sent by that id edits it. Uniqueness across a restart holds while the wall clock does not
  step back past the previous process's last stamp (the HLC is not persisted); the curator's check is the backstop.
- **`FsStore` refuses a page path that names its own layout** (engineering review ER41): a `sec` component (the
  directory of a page's sections), a component shaped like a stored object (`manifest.v1.json`), and a section id
  `manifest`, in any case, are refused at write (`WikiError::BadPath`). The propose route answers such a path 400
  and the MCP tool an error, before anything is queued (`WikiStore::check_write_path`); a proposal that reaches the
  curator anyway is dropped and counted (`Wiki::path_refusals`). A page an
  older store wrote under `sec/` is still read by name, listed, queried and erasable, and erasing or rewriting
  another page no longer deletes it. A page path that differs only in ASCII case from one in use (`notes` beside
  `Notes`, one directory on macOS's default filesystem, so the second write replaced the first) is refused too, and
  counted (`FsStore::case_refusals`); Unicode case and normalisation are not checked. `GitStore` likewise refuses a directory component ending in `.md` (page `x.md/y`
  had replaced page `x`'s file).
- **A `GitStore` publish states only its own changes** (engineering review ER39): when another writer pushed first,
  the store carries what it changed in its scope since the common ancestor, removals included, so a page it erased or
  retired stays gone at the tip, and every other path — another group's, or a page a second writer added to the same
  scope — keeps the remote's version. With no common ancestor (unrelated roots) a scoped store lays its subtree in
  whole. A second writer to the same subtree is kept off the remote by the appointment fence, not by the merge.
- **Not built:** a revision-consistent read on `FsStore` (the manifest pinning section versions, an on-disk format
  change that would need its own plan); an object-store `WikiStore` — the trait admits one and none ships; a node-independent store of its own —
  provisioning one is yours; garbage collection of orphaned
  sections in `FsStore`; a metric or endpoint naming the curator; a mirror that is current to the write — read the
  store, not the mirror ([companions § mycelium-wiki](../operations/companions.md#mycelium-wiki--durable-curated-canon)).
- **Evidence:** the [what-is-proven](../operations/what-is-proven.md) ledger has no row for the wiki on its own; the
  council-scale measurement is the row [ten councils writing one git store concurrently](../operations/what-is-proven.md#ten-councils-writing-git-store-concurrently),
  from [`plans/council-substrate-hardening.md`](../plans/council-substrate-hardening.md).

## Go deeper

- **Guide:** no guide chapter; the [examples README](../../mycelium-wiki/examples/README.md), and
  [21 § Run the demonstration](../guide/21-mandates.md#run-the-demonstration) for the curator's mandate.
- **Runbook:** [companions § mycelium-wiki](../operations/companions.md#mycelium-wiki--durable-curated-canon).
- **Design:** [`design/wiki-git-store.md`](../design/wiki-git-store.md),
  [`design/wiki-concurrent-edit.md`](../design/wiki-concurrent-edit.md) and
  [`design/transparency-council-substrate.md`](../design/transparency-council-substrate.md).
- **Code:** [`mycelium-wiki/src/`](../../mycelium-wiki/src/lib.rs) (`agent.rs`, `store.rs`, `git_store.rs`, `sink.rs`,
  `execution.rs`, `http.rs`).
