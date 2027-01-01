# dev/examples — the runnable suites

↑ [dev/](dev.md)

**Reader routes and coverage.** The [documentation front door](../../README.md) separates prospect,
developer, operator and researcher journeys; [capabilities](../../capabilities.md) maps mechanisms to
examples, operations and evidence. It is a reader grouping, not an additional architecture layer.
`scripts/check-materials.py` checks the resource targets and required routes; its mutation checks
prevent missing routes and named claim regressions from silently passing. Both are included in CI
and `make check`. **Routing by intent (2026-10-10).** The root [README](../../../README.md) routes first
by intent — *Build a fleet*, *Run a fleet*, *See it work*, *Check the evidence* — and this page's
[index](../../../examples/README.md) leads with the same four *See it work* examples (`conway`,
`provisioning_viz`, `procurement_authority`, `diagnostics`), then the five-step learning path, then the
matrix; the operations door keeps its own operator journey. `scripts/check-front-doors.py` (run by
`check-positioning.sh`) holds the structure and link targets, with anchors resolved; its mutation suite is
`scripts/test-check-front-doors.py` — rule in [`positioning.md`](../../positioning.md) § *The routes and
the five-step path*. HTML decks have reading mode, keyboard navigation and mobile layout; structural
checks do not replace browser or screen-reader review. **Feature pages (2026-10-20, plan
[`feature-pages.md`](../../plans/feature-pages.md) row F2).** [`docs/features/registry.toml`](../../features/registry.toml)
maps every id of seven sources — the glossary's quick-reference rows (each must carry an `<a id>`), the guarantee
and rule catalogues, the unit file's keys (read from `NodeCapabilityConfig`, checked against the headings), every
workspace crate's Cargo features (implicit ones included), the guarantees a companion registers in code, and the
workspace crates — to a feature page or to an exclusion with its reason (an entry at `page = "todo"` is refused); unknown registry keys
are refused. `scripts/check-feature-pages.py` (run by
`check-positioning.sh`) fails on an unmapped or stale id and checks each page's six sections, links and anchors
(the front-doors resolver, which now reads `<a id>` too), code items, configuration rows, named tests and
example; its mutation suite is `scripts/test-check-feature-pages.py`, and CI's `test-coverage` job runs it with
`--executed` so a page cannot name a test no job ran. A wiki page is not a source; the registry is.
**Since F3 and F4 (2026-11-07/08)** every registry entry has a page (no `todo` left), the gate also refuses a page
that no row of the capability map's mechanisms column, or no first cell of the front page's *The pages* table, lists,
and `--executed` attributes a test in a `src/bin/` target to that binary. What the gate cannot read — whether the
prose is still true, whether the example demonstrates the feature — is `/doc-coverage`'s feature-pages pass, recorded in
[`doc-coverage.md` § Feature pages](../../analysis/doc-coverage.md#feature-pages) with the next pass's baseline. Its
first run's lesson: a CI ✓ in the example index says the example ran, not that it checks anything — two cited
examples asserted nothing (`knowledge_layer` still does; `foodbank_federation` took the other's place and asserts each step) — and a scope named on a page holds only in a `compliance` build, which the published stem is not.


**Teaching the current surfaces.** [The developer tutorial sequence](../../develop/README.md#lessons-in-order)
connects stem differentiation, declarations, acceptance, authority, replay and observation.
`mycelium-wasm-host/examples/first_stem_fleet.rs` is the model-free starting point;
`examples/compare_stem_observations.rs` validates its exported declaration and joins
one observed snapshot through an explicit node-to-unit mapping. The consumer is
scenario-specific, not a generic monitor. Both run in the WASM-host CI job, including
missing-provider, unknown-unit, duplicate and schema refusals. Existing provisioning, authority and replay examples
remain the mechanism demonstrations; the tutorials do not duplicate their protocols.

**Index + doc standard:** [`examples/README.md`](../../../examples/README.md) is the front-door
index of every example, the shared-setup section (toolchain / Ollama / Python tier — so no README
re-explains it), and the **doc template** all example READMEs follow (`## Objective` · `## How to
run` · `## What it demonstrates` · `## Dev notes`; two variants — single-example and suite — sharing
one per-example block). `coop/` is the reference implementation of the suite shape. **Every example
directory now carries a README** following this template — including the companion/reason/guardrails
`examples/` dirs (added 2026-07-15), so the capability-matrix links land on run-docs, never raw source.

**Capability matrix — the single faceted index.** The front-door
[`examples/README.md` § The capability matrix](../../../examples/README.md#the-capability-matrix) is the
**source of truth**: one row per example, fingerprinted by stack layer (I gossip-KV · II signal-mesh ·
III consensus · IV capability/agent) **and** facet — *Level* (Intro/Adv, ★ flagship) · *Surface*
(Web/CLI) · *LLM* (real/mock/none) · *Audit* · *Metrics*. Update it when an example's layer **or** a
facet changes (a demo gains a browser UI, the metrics feature, a signed-audit surface). The same grid
rendered — colour-coded dots + facet chips + a per-layer summary strip, self-contained, opens offline —
is [`examples-layer-matrix.html`](examples-layer-matrix.html).
Layer explainers: gossip-KV [share state between nodes](../../develop/sharing-state.md) · signal-mesh
[send an event to the nodes it concerns](../../develop/events-and-scopes.md) · consensus [agree where only one answer may stand](../../develop/agreeing.md).

- **Starter ladder (zero-LLM, the junior-dev entry point).** `hello_mesh`
  (`examples/hello_mesh.rs`, ~25 lines: two agents on loopback share a KV value by gossip) →
  `hello_capability` (`examples/hello_capability.rs`, ~45 lines: one node advertises `math/double`
  and serves it, another resolves it *by name* and calls it over RPC — broker-less discovery in one
  file) → `llm_agent` (the richer, LLM-driven capability version). The README front-door leads with
  `hello_mesh`; guide chapters 01–02 explain them. Added #142/#143.
- **The v3 contracts axis' decisive demonstrations** (plan §12.1) — one per item, each a single
  file that walks its item's lifecycle and **ends by printing what it did not demonstrate**:
  `receipt_ladder` (the same write four ways — `set` · `set_with_receipt` · `set_requiring_sync` ·
  `set_with_replica_sync` — then a peer shut down and the store reopened, so `unknown` and
  `Buffered` are shown rather than described), `knowledge_layer`, and once `federated_domains`, now `foodbank_federation`. Since
  2026-09-19 CI **runs** them rather than only building them: building proves the API still
  compiles, running proves the demonstration still demonstrates. `replay_a_bundle`
  (`mycelium-sim/examples/`) is item 6's — a recorded sweep written as a bundle, replayed clean,
  then replayed against a deliberately broken version so the kernel names the exact effect that
  changed, then green again with the fix. Its bug is the *example's own*: injecting one into the
  library is a `cfg(test)` affordance and stays there, because a binary able to disable a
  durability fix would be a data-loss switch. `curator_handover` (`mycelium-wiki/examples/`, feature
  `git-store`) is item 5's — an appointment as a git ref, a re-appointment mid-stream, and the
  replaced curator's write refused **as a revocation** with nothing written. Building it found the
  fence reporting that refusal as a retryable conflict, which is the opposite advice; the fence's own
  tests check the transaction *text*, so this was its first end-to-end exercise. `control_envelope_viz`
  (`:8096`) is item 4's and **completes the set**: the same proposal stream past the control contract
  under all four profiles at once, so `observe` and `legacy` are visibly taking the *same* actions
  while one of them counts — the argument for shadow-first in one picture — and stepping to
  `enforce-allocated` spends the granted budget and then refuses, with the rejections recorded in the
  ledger. Being a browser showcase it runs continuously and is built rather than run in CI; the four
  CLI demonstrations are the ones CI runs.
  `strict_eligibility` (feature `tls`, CI-run since 2026-10-08) is item 5's second: the shipped history
  source `mandate::history_source::history_from_appointment_stream` end to end — a food co-op's members'
  assembly signs appointment records and heads, a member's node verifies them and its reader advances,
  and every `eligible_strict` verdict is asserted, including `Unknown` for a missing record and for a
  reader with no checkpoint, and the old-key revocation that does not end the history. Until then nothing
  outside the source's tests called it (doc-coverage run 21).
- **Food-Rescue Co-op suite** (`examples/coop/`, workspace member
  `mycelium-coop-examples`): **sixteen** demos (fourteen CI + two manual real-model) composed in one constructive world (depot
  nodes rescuing surplus food, no dispatcher) — mailbox_llm · stigmergy · elastic_intent ·
  provisioning ⭐ (the autonomic loop) · federation_facts · rotation · consensus ·
  llm_pipeline · mcp_toolgrowth (real **code arrival**, bridged over MCP) · llm_council ·
  catalog (the durable **library**: runtime-read origin, librarian, origin-death →
  peer-cache install) · diagnostics · procurement_authority (the AE gallery row on the public seam: an action
  nobody wrote a rule about is *authority not established*, not a denial; a denied action that ran anyway is
  reported as both) · card_feed (a fleet's copies report the card their agent runs, one
  signed batch in the shape NovusLens reads; Novus-i2/lens#425). The five **runtime-loading** demos (`catalog` ·
  `mcp_toolgrowth` · `provisioning` · `model_deploy` · `reheal_deploy`) each print a
  **`dynamically loaded artifact` banner** at startup via `coop::common::announce_loads`
  (a `LOADS: &[Loads]` const, mirrored in a `## Loads` doc block) — the CLI analogue of the
  browser [concepts box](ui-example-contract.md), declaring **content · type · loaded-from**.
  `ci_smoke.sh` runs the fourteen CI demos Docker-free (CI
  `coop-smoke`). Plus two **manual** code runs, `model_deploy` and `reheal_deploy`, which also run
  **as stem nodes in CI** against a pinned Ollama (the stem-examples suite —
  [testing](testing/testing.md#the-stem-examples-suite-the-same-demos-as-stem-nodes-x2-2026-09-30--10-01)).
  `model_deploy` — real GGUF weights **and their
  deployment profile** (system prompt + parameters, referencing the weights by content
  address — design §4.3.1) deployed through the artifact library into Ollama, generating
  real tokens under the governed profile (needs the Ollama daemon; deliberately not in
  the smoke). Per-demo docs: `examples/coop/README.md`; plan:
  `docs/plans/example-suite.md`. **The suite anchors the developer docs** (guide 00 /
  14-patterns / cookbook). Domain preference: constructive framings (microgrids, food
  redistribution), never war-room/crisis ([principle 7](../../philosophy.md#principle-constructive-domains)).
- **Visual showcases** (the `/state`-JSON + polling-canvas pattern `examples/conway.rs` established):
  browser-animated demos for pitch/booth/onboarding, run **continuously** (Ctrl-C to stop; **not** in
  any CI smoke). All browser examples follow the [UI-example contract](ui-example-contract.md):
  gateway+metrics on, Ops Console linked, opt-in audit, and a "what you're seeing" concepts box. `conway` (`cargo run --example conway --features metrics` → `:8090`, a 256-agent gossip-KV Game of Life,
  terminal ANSI **and** an HTML canvas) · `conway-gpu` (`cargo run --release -p conway-gpu`, a 512×512
  GPU/wgpu render) · `microgrid_viz` (`cargo run -p mycelium-blackboard --example microgrid_viz --features gateway,metrics` →
  `:8091`, the blackboard `rd`/`in` energy co-op with a live exactly-once badge) · `stigmergy_viz`
  (`cargo run -p mycelium-coop-examples --bin stigmergy_viz --features metrics` → `:8092`, pheromone reroute — opacity
  glow + dispatch routing around the busy depot) · `redistribution_viz` (`cargo run -p
  mycelium-tuple-space --example redistribution_viz` → `:8093`, the intake→sorted→routed→delivered
  pipeline flow) · `llm_council_viz` (`cargo run -p mycelium-coop-examples --bin llm_council_viz --features metrics` →
  `:8094`, the fan-out · synthesis · critic↔reviser-refinement DAG; `EchoBackend`, **no LLM key**) ·
  `provisioning_viz` (`cargo run -p mycelium-coop-examples --features wasm,metrics --bin provisioning_viz`
  → `:8101`, the **autonomic self-heal** loop — a capability self-provisions then heals onto a standby
  when the active node is killed, no coordinator) · `catalog_viz` (`… --bin catalog_viz` → `:8098`,
  **origin-death survival** — the librarian dies + its library is deleted, yet a late node still installs
  from a verified peer cache). Each opens `http://127.0.0.1:80xx/`. The six `*_viz` are **visual
  variants** of the batch demos (`microgrid` / `stigmergy` / `redistribution` / `llm_council` /
  `provisioning` / `catalog`), which remain the CI-gated versions; the four coop `*_viz` bins are
  *additional* to the sixteen above. A showcase paces its loop so the
  emergence is legible (e.g. a `THINK` dwell for the instant `EchoBackend`) — the batch demos race to
  completion, a showcase must be *watchable*.
- **Ops Console** (`examples/ops_console/` — `index.html` + README; adopter-surface Y3, D16/D28): **a static
  page** over gateway-enabled nodes' existing routes — `/stats`, `/gateway/fleet`, `/gateway/diagnose`,
  `/gateway/guarantees`, `/gateway/govern`, `/gateway/tuple/overview`, `/gateway/audit`, `/gateway/kv/keys`,
  `/metrics` — read by the browser from each node listed and merged on the page; its `:8099` server and
  `/api?host=…&path=…` proxy were removed in Y3. A node lets the page read it only by listing the page's
  origin in `gateway_cors_origins` (off by default; read-only routes, `GET`/`HEAD`; `src/agent/http/cors.rs`).
  Serve it with any static host on `:8099` and point it at `observed_fleet` (the three-node fleet CI renders
  it against in Chrome, `scripts/ops-console-render.sh`), a coop demo, or a showcase — each showcase and the
  coop bootstrap list `http://127.0.0.1:8099` (`microgrid_viz` `:9091` / `redistribution_viz` `:9093` need
  `--features gateway`, off by default in those companion crates; the community skill cluster has no
  setting for the origin, so the page reads it `blocked`). **Dev/reference tool, explicitly *not* a shipped control plane** — the
  library-not-platform line holds; a customer forks it or scrapes `/metrics` into Grafana.
  *Two-way linking (the `ui/viz` convention):* every browser demo self-advertises its UI as two KV
  keys — `ui/viz` = `http://host:port/`, `ui/label` = a short name — which the console reads from the
  target and surfaces as a live "↗ label" link; each dashboard carries the reverse "⚙ Ops Console"
  button pre-targeted at its own gateway. This spans both the visual showcases above **and** the
  browser *operator* demos brought onto the same dark theme — `three_node_demo` (chat `:8080`, mgmt
  `:8090`) and `llm_agent` (Mesh Control `:8100`, gateways `:9100`–`:9102`). One KV convention closes
  the loop both ways, and the console hard-codes no demo (a node that advertises nothing just hides the
  link). Any gateway example with a UI opts in with two `kv().set(...)` writes — reference:
  `redistribution_viz.rs`.
- **Agentic Flow Networks** (`examples/fluid_pipeline/`): 10-worker pool, 4-stage pipeline,
  `PIPELINE_MODE=pull` (canonical, tuple-space) vs `push` (baseline comparison). CI
  `afn-smoke`. Concept essay: `flow_networks.html`.
- **A2A LangChain/AutoGen** (`examples/a2a_langchain/`): external agents auto-discover
  Mycelium skills via the agent card (`/.well-known/agent-card.json`; the examples' clients still read the
  pre-0.3 path, kept for one release). An unmodified `a2a-sdk` client drives `a2a_sdk_node` in CI (`tests/a2a-sdk/`).
- **Strands fleet** (`examples/strands_fleet/`, post-360 row P): Strands agents on three nodes — a `Swarm` planning
  over `/a2a`, a courier holding the one `dispatch` mandate, sessions in the fleet through `strands-session-mycelium`,
  the hub stopped and the courier resumed on the depot. CI `strands-fleet`. The lesson it carries: a mandate is an
  **appointment** (one holder per scope and epoch *at each gateway's verifier* — each node's `GrantVerifier` keeps
  its own memory, so one holder fleet-wide is the authority's to keep by issuing one grant; a node's execution
  authority guards one scope), so "outside its mandate" is a role one agent was appointed to and another was not,
  not a per-agent permission list.
- **Skills / community cluster** (`examples/community/`, the `skillrunner` bin at `:9050`): LLM agents
  as first-class mesh citizens (skills = capabilities, live load-balancing). The de-facto **audit**
  demo — every invocation writes a signed audit record; the mgmt UI (`:9050/mgmt`) shows the trail
  (also `GET /gateway/audit` on `compliance`-built nodes).
- **Operational launchers** (`mycelium-tuple-space/examples/scrape_{fleet,worker}_node.rs`): not
  demos — env-configured, WAL-backed Primary + per-worker Client sidecars for an external scraper
  fleet (documented in that crate's examples README). Listed here because a category is a category
  even when it holds two files. **Config presets** (`examples/presets/*.toml`): `NodeCapabilityConfig`
  starting points for `capability_config`, not runnable examples.
- **Reasoning / LangGraph** (`examples/langgraph/` + `mycelium-reason/examples/`): the 7-rung
  LangGraph-on-Mycelium ladder (Python) over a Rust reason mesh — `reason_node` (the long-running
  gateway node the rungs drive), `reheal_node` (the deploy/reheal flagship, rung 6), `ollama_serve`
  (one binary: a local Ollama model served into the mesh with a live `llm-meta` ad + the
  OpenAI-compatible façade; manual, needs a daemon — 0.6.0), `openai_serve` (the **stacking**
  example: Mycelium over *any* OpenAI-compatible engine — PAIR, LM Studio, vLLM — static ad, runs
  deterministically against `examples/community/mock_llm.py`; 0.6.0), `fleet_reasoning`
  (all three Tier-3 wedges in-process). Guide:
  [use Python, TypeScript or an agent framework](../../develop/sdks-and-frameworks.md).
- **Guardrails** (`mycelium-guardrails/examples/`): `guardrail_wedge` (an off-allowlist caller
  structurally stopped at a Tier-C gate, with a cryptographic denial proof) + `guardrail_fleet` (all
  three policy tiers composed in one co-op fleet) + `guardrail_viz` — the **browser showcase**: fire
  invocations at the gate and watch admit/deny + the tamper-evident denial proof reconstructed live by
  a neutral observer; gateway + `ui/viz` (its `/gateway/audit` *is* the seal — `:8096`,
  `--features compliance,gateway,metrics-export`).
- **Wiki companion** (`mycelium-wiki/examples/`): `wiki_chat` — import documents, then chat grounded in
  the shared wiki (Phase-5 worked example) · `wiki_council_viz` — the browser showcase: a **live chat**
  over a fleet of wiki-grounded specialists (Transport · Energy · Planning · Budget), fan-out +
  synthesis with citations. Each specialist *phrases* its grounded answer via a **local model served on
  the mesh** — a local Ollama registered as the `llm/{model}` capability (`register_prompt_skill`),
  invoked over the mesh (`call_prompt_skill` → resolve + RPC); deterministic grounded-extraction
  fallback when Ollama is absent. Gateway + `ui/viz` (`:8095`, `--features gateway,llm,metrics`).
- Integration suite: **13 Docker scenarios** (`make test`, 4-node cluster) + the consistency
  overlay (`make test-overlay`, 3-node consensus); scale suites in
  [testing/scale-tests](testing/scale-tests.md).

## The declaration directories (X1, 2026-09-30)

Every example that advertises a capability, declares a requirement, defines a group or names a lane
has `examples/units/<example>/` — its units in the `capability_config` format, checked by
`mycelium wire-check` in CI (`scripts/wire-check-examples.sh`) and by the two-way gate
`tests/wire_check_examples.rs`: clean, and red the moment the last provider of any advertised capability is deleted, which
forces each example's caller to be written down as a requirer. The matrix's *Declared* column links
each row to its directory; `examples/units/README.md` names the examples that have none and why.

- `mycelium-effects/examples/counting_destination.rs` (v2.22.0) — `Counting<D>`, the refusal counter by kind and leg,
  the fifth rung's ledger of outcomes; `examples/units/catalog/README.md` names the two deployments of one
  declaration directory (a volume, an object store).
