# dev/companions — crates built on the public API

↑ [dev/](../dev.md)

Each companion depends on `mycelium` **only through its public API** — the composability
proof. Workspace members; scope builds with `-p` (a workspace-wide build pulls `wasmtime`
via wasm-host).

> **All three single-writer rings elect through `mycelium::election` (2026-09-24).** They used to
> elect by *lowest candidate node id wins*, independently — which is correct per ring and, across
> rings, hands **every** single-writer job to one node, because the same rule over the same
> candidates returns the same winner. That is P10, *a coordinator by accretion*
> ([taxonomy](../../../design/legible-emergence-taxonomy.md)), and it was both undetected and the
> default. Rings now order candidates by `hash(ring, node)` so different rings pick different
> winners, and the rule is **negotiated from the candidate set** (`election_rule`, a capability
> attribute) rather than flag-dayed — because a node-by-node rule change would leave two holders
> each believing itself correct, with neither resigning. A companion that adds a ring must pass its
> **own** ring name, or it orders identically to another and nothing is gained.

> These pages are maintainer-facing (design + rationale + gates). The **operator** runbook —
> durability/WAL, capability-ring failover, the wiki's node-independent store, teardown — is
> [operations/companions.md](../../../operations/companions.md). The **cross-cutting coordination
> decision** all three share — a ring-elected single-writer made safe by id-fencing / section-CAS,
> deliberately *not* the (CP, quorum-blocking) distributed lock, and the CAP framing (AP, paying in
> weaker consistency not availability) — is
> [design/coordination-approaches.md](../../../design/coordination-approaches.md).

- **[commitment.md](commitment.md)** — `mycelium-commitment/`: the **contract net**, the third
  coordination model (routes by *negotiation*). Why an award is a receipt-bearing operation, and why
  a pure award rule lets an award be checked rather than trusted.
- **[effects.md](effects.md)** — `mycelium-effects/`: the **transactional destination** — item 1's
  fourth receipt rung, the one the substrate never provides, because only a resource can say whether
  an effect happened there.
- **[sim.md](sim.md)** — `mycelium-sim/`: the **replay harness**. The companion with *no production
  surface*, deliberately: a shipped node does not link it.
- **[onboarding-checklist.md](onboarding-checklist.md)** — **what a new companion owes before it
  counts as landed**: a feature line, a CI job, Docker membership where it makes a cross-node claim,
  an operator row, a page here, a runnable demonstration, an SDK verb where it has a route. Carries
  the dated sweep; a companion missing a row is a lint finding, and *"not applicable"* is a valid
  answer only when it is written down.
- **[item-ledger.md](item-ledger.md), [its roles](item-ledger-roles.md), [its driver](item-ledger-driver.md)** — `src/item_ledger/`: what the tuple space's and the blackboard's stores will share —
  ids, one value for each item, the merge, the pages two stores compare by. Not a crate, and used by neither yet.
- **[tuple-space.md](tuple-space.md)** — `mycelium-tuple-space/`: pull-based pipeline buffer
  (Linda-style lanes). The load-bearing artifact for Paper 2a's pull-vs-push argument.
- **[blackboard.md](blackboard.md)** — `mycelium-blackboard/`: content-routed shared working
  memory (`claim(predicate)`).
- **[wiki.md](wiki.md)** — `mycelium-wiki/`: group-scoped, LLM-curated wiki — the durable, curated
  third primitive (a **store, not a service**: node-independent store + a recallable curator). Build
  phases 1–5 shipped 2026-07-03.
- **`strands-session-mycelium/`** (Python, post-360 row O, 2026-10-17) — a Strands Agents `SessionManager` over the
  Python SDK's KV verbs: one row per session, agent, message and swarm/graph under `strands/`, plus a per-agent count
  row so a reader can tell a missing tail from a short conversation. The design rule it shares with the checkpointer:
  **incomplete is never empty** (`IncompleteSession`, retriable), because Strands resumes by appending after the last
  message it read and would overwrite what it did not see. A failed message write is held and written in order, never
  skipped (Strands advances its index first, so a skip is a hole no retry fills). The edge that reads cannot close — a node
  holding none of a record, or an older version, cannot tell either from the real thing — is closed for **writes** by
  **claims**: each record and message index is decided once by a consensus write before it is written, so a stale
  node or a second writer is refused (`IncompleteSession`, `StaleWriter` + a fence), never overwrites. The cost is a
  quorum per write; `claims=False` restores last-writer-wins. A read claims nothing — it only looks the session's
  generation up — and a versioned write's retry reuses its token, as a message's did (ER28, 2026-11-28,
  `../.log/2026-11-28-er28-python-adapters.md`). A row is at most about 1.5 MiB — the gateway's 2 MiB
  request body, base64 — not `MAX_KV_WRITE_BYTES`. Building it found that the `mycelium` binary never voted, so a
  fleet of binaries timed out on every consensus write; it starts a listener now. Pinned to
  `strands-agents` 1.65.0 (1.61.1 until 0.1.1, unreleased, moved it for `mcp`'s advisories), the interface recorded in `tests/test_interface.py`; live suite in CI on three voting `mycelium`
  nodes (`strands-session-mycelium/README.md`).
- **`mycelium-wasm-host/`** — WS-E code mobility: the coordinator-free
  requirement→resolve→pull→advertise→serve→self-heal loop, Ed25519 provenance, mesh artifact
  pull, gossiped catalog, fuel limits (restart ≡ provisioning). PRs #32–#42; runbook
  `docs/operations/artifacts.md`. **Extended 2026-07-07 (artifact library, steps 1–5 —
  `docs/design/artifact-library.md`):** durable `FsLibrarySource` + signed manifest, the
  **librarian** role (serve + `artifact/librarian` cap + signature-scoped manifest→KV reconcile),
  capability-resolved pulls (`MeshArtifactSource::resolving`), and the **kind/runtime
  generalization** — `ArtifactRuntime`/`Installed` with `WasmHost` as one engine and `BlobRuntime`
  (streamed place-and-probe for models/data) as another; provenance binds the whole entry;
  **S1 (2026-09-28):** the HTTP store path split by size — `PrefetchingSource` bounded in memory
  and refusing by name, `DiskStagedSource` + `RangedBlobFetcher` staging a large blob to disk in
  `Range` pieces (`.log/2026-09-28-s1-streaming-http.md`); **W2 (2026-09-28):** the offline
  `mycelium wire-check` (`src/wire_check.rs`, pure over unit files, the mesh's own `CapFilter::matches`)
  reports *would bind by provisioning* / *unhostable entry* / *presence unhostable* from artifact
  descriptions and `[hosts]` tables — the operator's walk is `docs/operations/capability-lifecycle.md`
  (`.log/2026-09-28-w2-wire-check.md`); **the rest of the design-time tooling plan
  ([`docs/plans/design-time-tooling.md`](../../../plans/design-time-tooling.md), 2026-09-28 → 10-01):**
  the stem node `mycelium-stem` (R1/R2 — identical nodes that load what a unit file calls for), the
  `object_store` adapter (S2; S3 in CI, GCS only against a real bucket — S3 ◐), fuel by publisher
  (F1/D19 — `FuelPolicy`; a trap poisons a wasmtime instance, so the serve loop replaces it),
  proposed → shadow → accept (F2/D20 — manifest v2, the `{name}.shadow` lane), the gateway publish door
  (A3, `artifact_router_with_bindings`, feature `gateway`), declared blob activation (D21, `[[activation]]`,
  `activation.rs`, re-probed off the provisioner's lock; confined under an `[activation.confine]` profile
  or refused, never run unconfined — post-360 row M, `activation_sandbox.rs`,
  [security](../security.md#the-wasm-hosts-doors-2026-10-10-pr-586)) and declared model serving (D22,
  `[[serve]]`, `serve.rs`, feature `llm`) — each with its dated `.log/` entry, and the
  stem-examples suite that runs every artifact-shaped demo both ways
  ([testing](../testing/testing.md#the-stem-examples-suite-the-same-demos-as-stem-nodes-x2-2026-09-30--10-01));
  the probe is *consumed* — a per-round health pass withdraws failing installs (restart ≡
  provisioning is the health protocol). Real-model proof: the coop `model_deploy` demo.
  Security note: wasmtime is this crate's sandbox — keep
  `cargo audit` green on it (RUSTSEC-2026-0188 was found+fixed via audit, Run 28).
- **`mycelium-agentfacts/`** — WS-F/M16 federation edge: self-certified NANDA AgentFacts
  document (superset of the A2A AgentCard), CRDT-assembled domain endpoint, schema
  migrations. PRs #44–#49, #83–#88. Domain positioning:
  [coordinator-free-recursion](../../domain/theory/coordinator-free-recursion.md).
  **Knowledge-layer adapter (v3 item 3 PR 7, 2026-09-18):** `mycelium-agentfacts/src/knowledge.rs` —
  a *verified* self-signed document becomes a knowledge **claim** issued by its signing **key** (not the
  `node_id` string anyone can type). The kind is the point: `docs/design/knowledge-layer.md` §1's
  resolution rules never count a claim as evidence, so the adapter makes AgentFacts legible to the layer
  without making them more trusted. A tampered document yields no record at all.
- **`mycelium-reason/`** — the **v3.0 LLM-authoring DX companion** (a *different axis* from the
  coordination crates above — see [pattern-coverage](../../domain/pattern-coverage.md) → the LLM-DX
  axis). Three Tier-3 wedges: ① **capability-routed inference** (`InferenceRouter`: resolve → drop
  opaque → rank by `peer_load` fill → failover — resolution is load-blind, so the routing is a real
  layer, not a byproduct; `serve_model` = model-is-a-prompt-skill `llm/{model}` + attributed
  `llm-meta/{model}`), ② **fleet-reasoning traces** (`TraceRecorder`/`replay`/`narrate` on per-writer
  log substreams `reason/{run_id}/{node}` — a shared stream collides same-ms HLC keys; optional WS2
  audit-chain anchoring under `compliance`), ③ **artifact-aware resume** (`require_model` demand half;
  install half is wasm-host's `model_deploy`). Plus a content-addressed **blob tier**
  (`FsBlobStore`/`MeshBlobStore`/`spawn_blob_server`, ≤ 8 MiB per blob; the store bounded at 1 GiB by default since 0.9.0, post-360 row H — `open_with_quota`, 507 `quota_exceeded`; a `run_id` one bounded segment at every door, 400 `bad_run_id`) + `/gateway/reason/{blob,trace,route}`
  routes (`route` is the load-aware routing surface, #132; the OpenAI-compatible façade `/gateway/reason/v1/{chat/completions,models}`
  joined in 0.6.0, below — `mycelium-reason/src/http.rs` holds the whole set). Zero core changes, zero new locks.
  **0.10.0 (post-360 row R):** routing as policy — each candidate's preflight sees its declared `llm_meta::LOCALITY` and,
  with a `DataClassPolicy` (`reason_router_classified`), the request's class (`x-mycelium-data-class`, a principal floor
  a client cannot lower, the most restrictive by default); a refused candidate is passed over, `403` only when all are
  (`classify.rs`, `route.rs::call_inner`). **Python tier** (separate packages): the
  **`langgraph-checkpoint-mycelium`** `BaseCheckpointSaver` (index rows in KV `ckpt/`/`ckptw/`,
  payloads in the blob tier, cross-node `StateGraph` resume proven in CI; **0.1.1, 2026-09-05:**
  `alist` selects rows on the async client — a pure window/filter core with sync + async drivers,
  parity-gated without a node, `.log/2026-09-05-checkpointer-async-rows.md`; pending writes in LangGraph's
  `writes_sort_key` order and a `list` cursor on the scan's full key since ER28, 2026-11-28) and `mycelium.call_typed`.
  **Gateway bearer (2026-09-05):** `mycelium-py` 0.2.4 / `mycelium-ts` 0.1.1 take `token=` /
  `{ token }` on every handle (fallback `MYCELIUM_GATEWAY_TOKEN`), riding the pooled *and* SSE
  clients — before this neither SDK could reach a token-protected node at all (doc-coverage run 16;
  `.log/2026-09-05-sdk-bearer-token.md`).
  **0.2.0 (2026-10-05, realignment repairs S1–S5):** `mycelium-ts` 0.2.0 matches the gateway it talks to —
  64-bit values parsed and written **losslessly** (an HLC above 2⁵³ was rounded), the shapes and log-verb
  names the routes actually use, whole-second timeouts, an `sseStream` with a lifetime and a bounded
  buffer — and its live suite runs in CI against a real node; `langgraph-checkpoint-mycelium` 0.2.0 raises
  `IncompleteCheckpoint` (retriable) where a checkpoint's rows and blobs have not all converged, instead of
  reading it as absent or smaller (`.log/2026-10-05-ts-sdk-contract.md`,
  `.log/2026-10-05-checkpoint-incomplete.md`).
  **The SDKs' edges (post-360 row G, 2026-10-10 — py 0.2.10, ts 0.2.4, checkpointer 0.3.3):** one rule per
  language for what goes on the wire — `timeout_secs` in whole seconds rounded up (`mycelium._pool.whole_seconds`,
  `mycelium-ts/src/wire.ts`; the tuple `take` keeps `0`, its poll) and a caller- or row-supplied value as **one**
  percent-encoded path segment (`path_segment` / `pathSegment`), with `.`/`..` refused before any request because a
  URL parser resolves them even encoded; the checkpointer's blob id from a peer-writable row is the case that
  mattered (`../../kv/keys?prefix=` reached `/gateway/kv/keys` with the saver's bearer). `mycelium-ts` gained
  `SupersededError` and `scatterGather`'s defaults became the gateway's (`minOk` 1, 10 s). **SSE reconnect is not
  built:** no gateway SSE route sends an event id or reads `Last-Event-ID`, so there is no resume point; guide 10
  says what each stream loses on a drop (`.log/2026-10-10-sdk-edges.md`).
  **Every TypeScript request has a deadline (ER27, 2026-11-28):** `shardFor` and the `Blackboard`, `TupleSpace` and
  `Wiki` clients (and `PromptSkillClient`) sent theirs with no signal, so a stalled gateway held the caller for ever;
  the clients now take `timeoutMs` (default 30 s, `DEFAULT_TIMEOUT_MS`), and the grant, signal, mailbox and log
  streams a caller `signal`. `sseStream` reads its caller's signal before the request and
  before each event, and an abort ends the stream quietly at any point, so a worker whose signal is already aborted
  is never made a schedule candidate. The Eve loader's void tool answers empty text, and an interrupted
  `declareEveAgent` throws `EveDeclareError` with the unit's handle (`../.log/2026-11-28-er27-ts-sdk.md`).
  **Why a blob is missing (with 2.26.0, #542 — `mycelium-reason` 0.7.0, checkpointer 0.3.0):**
  `MeshBlobStore::fetch` returns a `BlobMiss` — `NotFound` / `Unavailable` / `Corrupt`, corrupt only when every
  copy currently on offer fails its address — and the route answers 404 / 503 / 502 with the reason in its body;
  damage at rest (a bad hash, an unreadable file) is corruption, answered by the stock server with a marker, and
  `put` of the right bytes repairs it; `IncompleteCheckpoint.reasons` reads the route's body, so a proxy's 502 is
  `unavailable` and a bare 404 `unsupported` (`.log/2026-10-07-s5-blob-reasons.md`).
  **A refusal is not a copy (0.7.1, #564):** a provider's RPC layer answering for it (caller context, provider
  enforcement) was read as corrupt; it is now read by its `reason` — transient (unknown signer, marker not yet seen, or
  none) is `Unavailable`, one that holds (removed, denied, a bad envelope) from every askable holder is `BlobMiss::Refused`,
  403 `refused` — the checkpointer's `unauthorized` until 0.3.1, its own `refused` since. The substrate's caller-context refusal is JSON with
  `CallerError::code` as its `reason` (`.log/2026-10-08-blob-refusals.md`).
  **COMPLETE (PRs #130–#136, 2026-07-08):** the crate + Python tier, the LangGraph example ladder
  (`examples/langgraph/` rungs 0–6 incl. the echo-CI **deploy/reheal flagship** + a router-robustness
  fix it surfaced — live-SWIM filter + fast failover, #134), the repo's first Python CI job, and guide
  chapter 15 + an Ollama-manual real-model variant. Plans: `docs/plans/mycelium-reason.md` +
  `…-examples.md`. **0.6.1 (2026-09-06):** the router **reserves atomically with ranking** (`pick_and_reserve`; the pure
  `score_and_pick` rule shared with `candidates()`) — 0.6.0 ranked from a snapshot and reserved later, so
  simultaneous callers could herd anyway (CI flake 2026-09-06; log `.log/2026-09-05-v3-contracts-axis.md`).
  **0.6.2 (2026-09-06):** the OpenAI façade **omits** the unknown prompt/completion split instead of reporting
  `0` (`mycelium.usage.split_known: false`) — the honesty defect the resource-accounting proposal (plan rev 1.6)
  named first.
  **0.6.0 (2026-09-04, the PAIR imports — plan addendum of that date):** ①
  gained **local in-flight reservations** (open calls per provider weighted into the rank,
  `reservation_weight`; node-local, never gossiped — lock-order row 36; the herd gate
  `reservations_spread_concurrent_calls_across_equal_providers`), the **OpenAI-compatible
  façade** `/gateway/reason/v1/{chat/completions,models}` (any OpenAI client → mesh client by
  base URL; same router as `/route`), and the **`llm_meta` vocabulary** (`engine`/`warm`/
  `vram_used_mb`/…) with `ModelReg::refresh_meta` (retract observed before re-advertise — makes
  a tokio ordering explicit; the race did not reproduce) and the `ollama` feature's collector (`OllamaProbe`, `spawn_meta_refresher`,
  examples `ollama_serve` + `openai_serve` — the latter the stacking form over PAIR / LM Studio /
  vLLM, mock-engine runnable). Found on the way: merged `with_http_routes` routers bypassed the
  gateway auth layer — fixed in core ([security](../security.md)). Coherence assessment (philosophy /
  strategy / architecture — compliant; the façade is an adapter over prompt skills, labelled so; the
  reservation default is a static knob): [.log/2026-09-04](../.log/2026-09-04-pair-imports.md).
  **Knowledge-layer trace adapter (v3 item 3 PR 7, 2026-09-18, feature `knowledge`):**
  `mycelium-reason/src/knowledge.rs` — a `TraceEvent` becomes a knowledge **observation** (a report, never
  evidence), with `derived_from` links **only where the caller asserts them**; the batch form
  `observations` is link-free *by construction* — it has no parameter through which derivation could be
  supplied, so HLC adjacency can never be manufactured into causation (record §6). The adapter needed
  `mycelium::hlc` public (it was `pub(crate)`; re-exported additively, since `mycelium-core` already commits
  to it) — a companion handing out packed HLCs had no public way to read them.
- **`mycelium-commitment/`** — the **v3 commitment companion** (§6.9 CN1, 2026-09-18): the contract net as
  five records, each with a mechanism the substrate already has — announce (a declarer-owned head `cn/{req}`),
  offer (`append`), award (the tuple-space election's lowest-participant rule, written with `set_with_receipt`
  under `cn/{req}/award` — **a receipt, never a KV write alone**), report (`append`; outcome or *unknown*), assess
  (`append`, Ed25519-signed by whoever has standing; unsigned = unproven). One award per requirement — a second is
  *refused*, never overwritten; no offers is a visible state; nobody assigns another participant's obligation.
  The gallery entry `examples/redistribution_cn.rs` re-runs the redistribution workload the tuple-space and
  blackboard examples run, so the three coordination models meet on one workload; CI job `commitment`. **CN2
  (partial):** `commit_award_linearizable` — the award through a consensus round, so of two racing declarers
  exactly one commits and the other is `AlreadyAwarded` with the committed award — and the double-award witness
  as an explicit interleaving (the plain path lets both commit, LWW keeps one). The replay half is **pinned as a
  gap**: a whole-node recording diverges on task interleaving, the scheduler seam's row. **CN3:**
  `commit_award_under_mandate` — the acceptor's own mandate, checked against the requirement's
  `ResourceAuthority` before any write; a stale holder is `Superseded`, another holder's mandate refused by name.
- **`mycelium-effects/`** — the **v3 effects companion** (item 1 PR 5, 2026-09-18): the *destination-commit*
  receipt as a reference destination. The substrate provides three of item 1's four receipts and never the fourth,
  because only the caller's resource can say whether an effect happened there. `EffectDestination` commits the
  `operation_id` dedup row and the business change **in one transaction**; `SqliteDestination` is the reference
  (`rusqlite` bundled, quarantined here — core carries no database), with `IMMEDIATE` transactions so racing
  appliers serialise and exactly one is `Fresh`. Same id + different content is `Conflict`; a failed transaction
  leaves no dedup row; a deadline overrun is `DeliveryUnknown`, never "nothing happened", and a retry resolves it as
  `Replayed`. Justified where the exactly-once tracker overlay was declined (`docs/design/contracts-receipts.md`
  §6): it sits *beyond* both companions, at the resource, and couples neither. The in-process half (the plan's §13
  fiber runtime) is beyond v3. **PR 6 (feature `tuple-space`):** `tuple_consumer` — `take`, commit the effect
  under `tuple/{ns}/{stage}/{id}`, *then* `ack`/`complete`; a re-delivered item replays, a refused one stays in
  flight. Optional, so the core couples to neither companion.
- **`mycelium-guardrails/`** — the **v3.0 structural-guardrails companion** (the second primary;
  *different axis* again — [pattern-coverage](../../domain/pattern-coverage.md) → Structural guardrails).
  *What an agent may do*, one tier-labelled `Policy` → `apply()` compiling to **Tier A** boundary
  (self-imposed prevention) · **Tier B** `AgentPolicy` (self-imposed at state transitions) · **Tier C**
  `authorized_callers` (hard prevention — unauthorized invoke rejected at the provider + the denial
  **sealed** into the tamper-evident chain). `Policy::strength_report()` discloses each clause's tier —
  the design's honesty; the **`prove_denials` verification tool** reconstructs the chain and proves the
  guardrail fired (*provable-stopping*, not global negative proof). Self-imposed (no remote policy
  authority — the chokepoint non-goal). Examples `guardrail_wedge`/`guardrail_fleet`, guide chapter 16.
  PRs #137–#139; zero new locks. Plan: `docs/plans/mycelium-guardrails.md`.

> **Versioning & distribution (companions).** The two v3.0 companions ride **independent version
> lines**, *not* the 2.x substrate train (they compose the public `mycelium` API only):
> `mycelium-guardrails` **1.0.0** — scope feature-complete, **API frozen** (the remaining limits are
> by-design of the coordinator-free model, not gaps); `mycelium-reason` **0.6.0** — mature but
> deliberately **pre-freeze** (real-backend / chunked-blob / conversation-memory / run-level-evals
> still open). **"v3.0" is the epoch, not a crate version** — the substrate stays 2.x (`ROADMAP.md` →
> v3.0). The whole workspace is distributed **by git tag, not crates.io** — the `mycelium`/
> `mycelium-core` crates.io names are held by an unrelated dormant 2019 project, so install is via
> git-tag deps (a companion dep resolves the workspace-internal `mycelium` automatically): snippets in
> [`building-on-mycelium.md`](../../../guide/building-on-mycelium.md) §1. See
> [dev/history](../history.md) → *Companion re-versioning* (2026-07-26).

Both tuple-space and blackboard implement the **exactly-once-effect contract** — the shared
artifact is the *contract*, not code (`docs/design/exactly-once-effect.md`; a shared overlay
was examined and declined-with-evidence).

## The coordination-primitive taxonomy

The public-API coordination primitives form one axis — *how a consumer finds what it needs*:
tuple-space routes by lane **position** (transient, blocking `take`), blackboard by content
**predicate** (transient, competitive `claim`). The **durable** slot is filled by
**[`mycelium-wiki`](wiki.md)** — a group-scoped LLM-curated wiki (curated, compounding, re-read), the
long-term-memory sibling of the blackboard's working memory. **Build phases 1–5 shipped 2026-07-03**
(page: [wiki.md](wiki.md)); the design shape below is now the implemented one. Plan:
`docs/plans/mycelium-wiki.md`.
**Control-plane / data-plane:** the corpus is **not** in gossiped KV —
it lives in a **node-independent, pluggable store** (shared FS dir / S3 / doc store); a group node
runs a **curator** service that serialises writes, runs the LLM ingest/lint, and **brokers access**,
while group agents **read the store directly, in parallel**. Mycelium is the control plane — curator
election + ring-failover, the store-location pointer, the small evaporating proposal queue in KV, the
MCP tool — never the storage. This is the wiki pattern's *native* shape (files + an LLM curator +
direct reads, exactly how this very `docs/wiki/` works), so the concurrent-prose-merge problem
dissolves into single-writer-curator + the store. The earlier KV-native section-CRDT is retained as
the **disconnected / no-external-store variant** (design record `docs/design/wiki-concurrent-edit.md`
§1–§2); the identity model + curator state machine carry over. Composes with Postgres (metrics) + RAG
(background) by a shared id namespace — it is the specific/authoritative/maintained layer, not a
replacement for either.
