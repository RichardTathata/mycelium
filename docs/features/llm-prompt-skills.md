# LLM prompt skills

## What it is

In a build with `llm`, any node can host a prompt skill: a capability backed by an OpenAI-compatible model, its prompt
template stored in the gossip KV under `prompts/{ns}/{name}` and read fresh on every call. The hosting node advertises
the capability and serves `llm.invoke` calls; any node calls it by name and the mesh finds a provider. Because the
template is an ordinary key, updating it takes effect on the next call, fleet-wide, with no restart. `llm.invoke` is a
protected kind, so the gateway's LLM doors run the action preflight before a call is sent.

## When to use it, and when not

- **Use it when** a model call should be a fleet capability — callable from any node or SDK, with the prompt managed as
  shared configuration rather than baked into code.
- **Not when** the skill should be its own long-lived node defined by a manifest, which is a [skill](skills.md); and
  not when several models should be chosen among per request, which is the [reason router](reason-router.md).

## Turn it on

This feature is turned on in code: build with `llm`. The published node is built with it and can call a prompt skill
another node hosts, over `/gateway/llm/call`, but it hosts none — its binary never registers one — so the hosting node
is your own code.

- [`register_prompt_skill`](../../src/agent/llm_handle.rs) with a `PromptTemplate` and a backend: the template is
  written, the `llm.invoke` receiver registered, and the capability advertised last; dropping the handle retracts it.
  Registered again under the same name while the first handle lives — a replacement, with the same backend object or
  a new one — the newest registration's backend serves; dropping the older handle changes nothing, dropping the
  newest restores the older one's backend and advertisement, and only the last removes them
  ([§137](../guide/deprecations.md)). The template is cluster configuration, not a registration's: the newest
  write stays.
- [`call_prompt_skill`](../../src/agent/llm_handle.rs) from any node; over HTTP, `POST /gateway/llm/call` under
  `llm:invoke` — a scope checked only in a build with `compliance` (the published node has it); without it any valid
  bearer reaches the route.
- [`update_prompt`](../../src/agent/llm_handle.rs): replace the template; the next call reads it.
- [`delete_prompt`](../../src/agent/llm_handle.rs): tombstone the template. It does not withdraw the skill: a node
  serving it keeps advertising it while its handle lives, and a call routed there is answered `template_not_found`,
  with nothing reaching the model; drop the serving handles to withdraw it (ER35, R22).
- `OpenAiBackend::new` follows no redirect; build it `.with_egress(policy)` to gate its endpoint, or
  `.with_credentials(gate)` to have the node attach its key ([credentials at egress](credentials-at-egress.md)).
- `the_llm_invoke_receiver_exists_when_a_prompt_skill_is_registered`, in [`src/agent/llm.rs`](../../src/agent/llm.rs).

## See it work

The [example index](../../examples/README.md#the-capability-matrix) lists
[`mailbox_llm`](../../examples/README.md#the-capability-matrix): a kitchen node registers the prompt skill
`routing/suggest` over a test backend, and a depot finds it by capability and invokes it. CI runs it.

## What it guarantees, and what it does not

- No guarantee or rule id of its own: a call through the gateway's LLM doors is [`ae.preflight`](../reference/rule-catalogue.md#aepreflight)'s,
  and a template update is an ordinary KV write.
- **At a provider with [provider enforcement](provider-enforcement.md)** the node's `llm.invoke` receiver runs
  [`provider.enforcement`](../reference/rule-catalogue.md#providerenforcement) before a backend is called (since
  2.41): the provider's policy decides `llm.invoke` on `prompt:{ns}/{name}@{provider}`, so it needs a rule that
  permits it. A refusal is `{"error": reason, "detail": sentence, "code", "data"}`; `/gateway/llm/call` answers it
  `403` — `429` when the provider's cohort budget is full (`at_capacity`), `409` for a call stopped while it ran
  (`cancelled`) — and `/gateway/llm/stream` as an error event. A call whose authority lapses while the backend
  runs is dropped and answered `cancelled`; a model endpoint that has already begun is not stopped.
- **No invented answers** (ER24, decision D7's first PR). `OpenAiBackend` answers a completion with no choice, or a
  first choice with no `content` (a provider's refusal reads this way), as `LlmError::Api`, never `Ok("")`; a reply
  with no `output` is `502 no_output` at `/gateway/llm/call` and the `no_output` error event at `/gateway/llm/stream`.
  The provider's own empty string is its answer. `skillrunner` (`NoChoices`, `NoContent`) and `mycelium-reason`'s routes
  (`502 no_output`) read a missing answer the same way. Two `[[serve]]` sections of one name keep the skill while either's
  install is live (ER10; pinned by `two_serve_sections_for_one_name_keep_the_skill_while_either_is_live`).
- **Not built:** output quality — the substrate routes and records the call, not what the model says; a template is
  last-writer-wins, so two concurrent updates keep one; a prompt skill is not on the A2A card, and `/a2a` refuses it
  by name; a provider's refusal relayed as such, in a field beside the content (D7's second PR, decided with the
  SDKs) — today it is the error above, its text not carried.
- **Evidence:** the [what-is-proven](../operations/what-is-proven.md) ledger has no row for prompt skills on their own.

### Variables in a template

In `user_template`, `{{input}}` is always replaced with the caller's input string.
`{{node_id}}` and `{{skill_name}}` are injected automatically. Additional key-value
pairs can be passed in the `context` map and referenced as `{{key}}`.

## Go deeper

- **Guide:** [tools and agents](../develop/tools-and-agents.md#offer-a-model)
  and [§ Live prompt-template updates](../develop/tools-and-agents.md#offer-a-model).
- **Runbook:** [watching the fleet](../operate/watching-the-fleet.md); [rbac](../operations/rbac.md) for `llm:invoke`.
- **Design:** no design record; the guide is the record.
- **Code:** [`src/agent/llm_handle.rs`](../../src/agent/llm_handle.rs) and [`src/agent/llm.rs`](../../src/agent/llm.rs);
  the gateway's door in [`src/agent/http/llm_bridge.rs`](../../src/agent/http/llm_bridge.rs).
