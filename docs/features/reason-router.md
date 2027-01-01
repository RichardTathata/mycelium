# The reason router

## What it is

`mycelium-reason` is the reasoning companion. Its centre is the `InferenceRouter`: a model call goes to a healthy node
serving that model, with no central proxy — it resolves the model's providers, drops opaque nodes, ranks the rest by
their load trail and its own in-flight reservations, and fails over down the list. It is reachable from Rust, at
`POST /gateway/reason/route`, and through an OpenAI-compatible façade, `POST /gateway/reason/v1/chat/completions`,
where a client's `model` becomes an `llm/{model}` route across the fleet. Beside it: replayable, HLC-ordered reasoning
traces, a model-dependency wait for a resumed graph, and a bounded, content-addressed blob store the Python LangGraph
checkpointer uses. With an action evaluator, routing is decided as policy ([inference routing](inference-routing.md)).

## When to use it, and when not

- **Use it when** several nodes serve the same model, callers should not know which, and a dead or busy server should be
  routed around — from Rust, an OpenAI-speaking client or LangGraph.
- **Not when** you need output quality judged: routing is about where a call goes, not what the model says; and the
  locality a policy decides on is the provider's own declaration.

## Turn it on

This feature is turned on in code, from the `mycelium-reason` crate. Its features: `llm` for the serve side
(`serve_model`); `gateway` for the HTTP routes; `compliance` to anchor a trace into the audit chain; `ollama` for the
collector that fills a served model's `llm-meta` ad from a local daemon; `knowledge` for the trace's knowledge-layer
adapter ([knowledge layer](knowledge-layer.md)).

- [`serve_model`](../../mycelium-reason/src/route.rs) with a [`ModelProfile`](../../mycelium-reason/src/route.rs)
  (`llm`): advertise a model and its metadata.
- [`InferenceRouter::new`](../../mycelium-reason/src/route.rs) and `call`: route a call; a
  [`RouterConfig`](../../mycelium-reason/src/route.rs) sets the ranking and failover.
- [`reason_router`](../../mycelium-reason/src/http.rs) (`gateway`): mount the routes with `with_http_routes`;
  `reason_router_classified` adds the data-class door.
- [`OllamaProbe`](../../mycelium-reason/src/ollama.rs) and `spawn_meta_refresher` (`ollama`). A daemon that answers
  `/api/ps` with an error, or with no process list, is a failed probe and the last-good ad stands — not a cold model
  (R9-07, `an_error_from_the_process_list_is_a_probe_error_not_a_cold_model`).
- `ModelQuery::constraints` are each tested against the `llm-meta` ad, so a range on one attribute keeps both bounds
  (R9-04, `a_range_on_one_attribute_keeps_both_bounds`); a repeated `ModelProfile` key replaces the earlier value in
  either order (R9-11).
- **A reply with no `output` is a failed attempt** (ER24): the router fails over, and when every attempt failed so the
  routes answer `502 no_output` (`/gateway/reason/route`'s `error`, the OpenAI façade's `error.code`), as the gateway's
  LLM doors do — never a completion with empty content (`a_reply_with_no_output_is_not_an_empty_completion`).
- `route_and_failover_across_providers`, in [`mycelium-reason/tests/reason.rs`](../../mycelium-reason/tests/reason.rs).
- **A trace anchor** (`compliance`): [`TraceRecorder::anchor`](../../mycelium-reason/src/trace.rs) seals the run's
  chained SHA-256 ([`trace_digest`](../../mycelium-reason/src/trace.rs) over each record's key and value bytes as
  stored — no canonical form, so no event another writer appends can make the run un-anchorable, and a record rewritten
  in any byte no longer matches) into the node's audit chain, naming `"form":"raw"`;
  [`verify_anchor`](../../mycelium-reason/src/trace.rs) reads the node's audit stream once,
  takes the latest record that is the node's own (checked by its own signature under the node's trusted keys; the chain
  link is not needed, so a lost earlier slot does not hide it) and an anchor (a look-alike at the same target is
  skipped), and rehashes the run. An anchor that names no form (mycelium-reason 0.12.x and earlier) or another one is
  refused, each by its own reason and never as a changed run ([upgrade note](../guide/deprecations.md#265-an-agentfacts-record-or-a-trace-anchor-outside-the-one-signed-form-does-not-verify-300-1104)).
  Tests: `the_trace_digest_is_pinned`,
  `an_anchor_verifies_from_its_sealed_record`, `an_injected_event_still_anchors_and_a_rewritten_one_fails`,
  `an_anchor_that_does_not_name_the_raw_form_is_refused`, `a_rewritten_anchor_record_is_not_read`,
  `a_look_alike_record_after_the_anchor_does_not_hide_it`, `a_tombstoned_earlier_audit_record_does_not_hide_the_anchor`,
  `a_forged_or_moved_anchor_record_is_not_read`. Its `Ok` is a
  [`VerifiedAnchor`](../../mycelium-reason/src/trace.rs) naming the anchor that matched (seq, HLC, events): a deleted
  newer anchor falls back to the latest remaining one, since the audit chain's truncation is not detected
  ([what-is-proven](../operations/what-is-proven.md#audit-chain-truncation-is-detected)), so compare it with the anchor
  you expect (`a_deleted_newer_anchor_falls_back_and_ok_names_the_older_one`).

## See it work

[Ask for a model, and not for a machine](../examples/fleet-reasoning.md) shows it as a moving diagram and walks through
the code of [`fleet_reasoning`](../../examples/README.md#the-capability-matrix), which CI runs on every change with
an echo in place of a model. [`reason_node`](../../examples/README.md#the-capability-matrix) and
[`reheal_node`](../../examples/README.md#the-capability-matrix) keep a gateway up for the Python side
([Carry on with a conversation on another machine](../examples/langgraph.md)).

## What it guarantees, and what it does not

- No guarantee or rule id of its own: a routed call through the gateway is
  [`ae.preflight`](../reference/rule-catalogue.md#aepreflight)'s, each candidate decided before dispatch.
- **Not built:** load-aware routing beyond the trail and this router's own reservations — another router's in-flight
  calls are not seen; blobs above 8 MiB (one RPC frame) or a store past its quota (1 GiB by default; nothing evicts);
  read-your-writes across nodes — checkpoint metadata is gossip-eventual; a trace anchored into the audit chain, except
  under `compliance`.
- **The blob store's quota counts what is on disk.** A put past the quota is refused (`507 quota_exceeded`); a repair of
  a damaged copy costs only its growth, a repair that does not grow usage is admitted even past the quota, and a failed
  repair gives back what it reserved (engineering review 2026-11-26, §9, R23).
  `a_repair_releases_its_growth_on_failure_and_a_shrinking_repair_passes_at_quota`, in
  [`mycelium-reason/src/blob.rs`](../../mycelium-reason/src/blob.rs).
- **A cancelled call is final** ([§110](../guide/deprecations.md)): a provider's answer that the call was cancelled
  (`data.reason` `cancelled`, or `call_mandate_not_established` with `data.cause` `revoked`) ends the route with
  `RouteError::Cancelled` (`409` at the façades); no other provider is tried, since a retry would carry a new,
  uncancelled `call:` term. `a_cancelled_call_is_not_retried_on_the_next_provider`, in
  [`mycelium-reason/tests/reason.rs`](../../mycelium-reason/tests/reason.rs).
- **Evidence:** the ledger row
  [a routed model call is decided per candidate](../operations/what-is-proven.md#routed-model-call-decided-per-candidate).

### What a provider says about its model

The ad is a plain attributed capability, so any key
is *expressible*; `mycelium_reason::llm_meta` fixes the names, types, and sources that mean the
same thing fleet-wide, so a constraint written on one node matches an ad written on another:

| attribute | type | source |
|---|---|---|
| `ctx_window` | Integer | engine (`/api/show`) or profile |
| `family` | Text | engine or profile |
| `engine` | Text | serve side: `ollama` · `lmstudio` · `openai` · `echo` |
| `warm` | Bool | engine process list — weights resident now (a cold model pays its load first) |
| `vram_used_mb` | Integer | engine process list |
| `vram_free_mb` | Integer | embedder-measured (`nvidia-smi`, Metal) — engines do not report it |
| `tokens_per_sec` | Float | embedder-measured decode throughput |
| `param_size` · `quant` | Text | engine (`/api/show`) |
| `locality` | Text | serve side: `in_domain` (an engine on this fleet) · `external` (the backend calls off the mesh) — `ModelProfile::in_domain()` / `external()`; what an inference-routing policy decides on ([guide 20](../guide/20-authorising-actions.md#deciding-where-data-may-go-inference-routing-as-policy)) |

Static attributes ride the profile (`ModelProfile::new(m).with(llm_meta::CTX_WINDOW, …)`);
dynamic ones are re-advertised by `ModelReg::refresh_meta`, which retracts the old ad and
*observes* the retraction before publishing the new one. The **Ollama
collector** (feature `ollama`: `OllamaProbe` + `spawn_meta_refresher`) fills the vocabulary
from a local daemon — `/api/ps` for `warm`/`vram_used_mb`, `/api/show` for the statics — and
keeps the ad current. The `ollama_serve` example is the whole story in one binary: serve a
local model into the mesh with a live ad and the façade, on as many machines as you like.

### How calls in flight are counted

The pheromone is the provider's self-report and reaches you a
gossip hop after it changes; between your dispatch and that update, the only evidence a
provider is busier than its trail says is what *you* sent it. So each call the router has
open against a provider counts as a **node-local reservation** weighted into the rank
(`RouterConfig::reservation_weight`, default 0.1). Without it, N concurrent callers on one node
read the same stale fill and — via the deterministic id tiebreak — all pick the same provider.
The reservation is never gossiped and never written as a pheromone: local knowledge composed
with the shared medium, not a global schedule.

### The OpenAI-compatible door

`POST /gateway/reason/v1/chat/completions`
and `GET /gateway/reason/v1/models` speak the OpenAI chat wire shape, so any OpenAI-speaking
client becomes a mesh client by changing its base URL to
`http://node:port/gateway/reason/v1` (when the gateway is token-protected, the gateway bearer
is its API key). The `model` field is the `llm/{model}` capability; the call is routed exactly
as `/route` routes it. Mapping, honestly: the last `user` message is the prompt skill's
`input`, `system` messages join into context `system`, earlier turns render into context
`history` (a template that wants them says `{{system}}`/`{{history}}`); `max_tokens` and
`temperature` are bound by the serving template, not the request; `stream: true` is honoured
as a one-chunk SSE stream (the mesh RPC is not streamed); `usage.total_tokens` is what the
backend reported and the prompt/completion split is unknown — so `prompt_tokens` /
`completion_tokens` are **absent**, not `0`, and `mycelium.usage.split_known` is `false`.

## Go deeper

- **Guide:** [use Python, TypeScript or an agent framework](../develop/sdks-and-frameworks.md), including
  [several nodes with the same model](../develop/tools-and-agents.md#several-nodes-with-the-same-model) and
  [§ Honest limits](../develop/sdks-and-frameworks.md#limitations).
- **Runbook:** [companions](../operations/companions.md).
- **Design:** [`plans/mycelium-reason.md`](../plans/mycelium-reason.md).
- **Code:** [`mycelium-reason/src/`](../../mycelium-reason/src/lib.rs) (`route.rs`, `http.rs`, `trace.rs`, `blob.rs`,
  `ollama.rs`).
