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
  skipped) and rehashes in the form it
  names — the legacy serde_json form for an anchor that names none (mycelium-reason 0.12.x and earlier; #933,
  [deprecations §248](../guide/deprecations.md#248-agentfacts-signatures-verify-over-rfc-8785-as-well-as-the-legacy-form-counted-the-trace-anchor-hashes-its-records-as-stored-and-names-its-form-unreleased-933)). Tests: `the_raw_trace_digest_is_pinned`,
  `an_anchor_verifies_from_its_sealed_record`, `an_injected_event_still_anchors_and_a_rewritten_one_fails`,
  `a_legacy_anchor_verifies_by_the_legacy_rehash`, `a_rewritten_anchor_record_is_not_read`,
  `a_look_alike_record_after_the_anchor_does_not_hide_it`, `a_tombstoned_earlier_audit_record_does_not_hide_the_anchor`,
  `a_forged_or_moved_anchor_record_is_not_read`. Its `Ok` is a
  [`VerifiedAnchor`](../../mycelium-reason/src/trace.rs) naming the anchor that matched (seq, HLC, events): a deleted
  newer anchor falls back to the latest remaining one, since the audit chain's truncation is not detected
  ([what-is-proven](../operations/what-is-proven.md#audit-chain-truncation-is-detected)), so compare it with the anchor
  you expect (`a_deleted_newer_anchor_falls_back_and_ok_names_the_older_one`).

## See it work

The [example index](../../examples/README.md#the-capability-matrix) lists
[`fleet_reasoning`](../../examples/README.md#the-capability-matrix): a three-node co-op where a coordinator's model calls
are routed and failed over, its reasoning traced and replayed, and a model dependency awaited. CI runs it against a
mock engine. [`reason_node`](../../examples/README.md#the-capability-matrix) and
[`reheal_node`](../../examples/README.md#the-capability-matrix) keep a gateway up for the Python side.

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

## Go deeper

- **Guide:** [15, reasoning and LangGraph](../guide/15-reasoning-and-langgraph.md), including
  [§ The three differentiators](../guide/15-reasoning-and-langgraph.md#the-three-differentiators-mycelium-reason-tier-3) and
  [§ Honest limits](../guide/15-reasoning-and-langgraph.md#honest-limits).
- **Runbook:** [companions](../operations/companions.md).
- **Design:** [`plans/mycelium-reason.md`](../plans/mycelium-reason.md).
- **Code:** [`mycelium-reason/src/`](../../mycelium-reason/src/lib.rs) (`route.rs`, `http.rs`, `trace.rs`, `blob.rs`,
  `ollama.rs`).
