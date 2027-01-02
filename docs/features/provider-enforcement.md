# Provider enforcement

## What it is

With provider enforcement on, every protected call a node receives — `mcp.invoke`, `skill.invoke`, `llm.invoke`,
any kind in `protected_rpc_kinds`, and a hosted capability's `cap.invoke/{ns}/{name}` — runs the same action
preflight a gateway runs, as the
[enforcement point](../guide/00-concepts.md#enforcement-point) `provider`, before any handler sees it. It applies
whichever door the call came through — a gateway, a member's direct call, or the SDK serve stream — at the five
receivers the node itself serves protected work through: `rpc_rx`, the MCP tool loop, the bridged MCP loop, the SDK
serve stream and the built-in `llm.invoke` provider that answers a prompt skill. **Not at every receiver there is:**
`bulk_serve` and an application's raw receiver are not decided (stated below). A presented mandate
is verified by the node's own execution authority, never taken from a gateway, and the decision is recorded in the
node's evidence journal.

## When to use it, and when not

- **Use it when** a provider must not rely on every caller having passed a gateway: members can reach it directly,
  or more than one gateway fronts it.
- **Not when** the node has no action evaluator to attach: enforcement then fails closed and refuses every protected
  call with `no_evaluator`.

## Turn it on

This feature is turned on in code, in a build with `gateway` and `tls`.

- [`with_provider_enforcement`](../../src/agent/mod.rs): turn it on; with no evaluator attached, protected work is
  refused.
- [`with_action_evaluator`](../../src/agent/mod.rs): the evaluator that decides ([authorising actions](action-authorisation.md)).
- [`with_execution_authority`](../../src/agent/mod.rs): verifies a presented mandate at this node
  ([mandates](mandates.md)).
- [`with_cohort_budget`](../../src/agent/mod.rs): optionally, caps a declared population together at this provider;
  it applies with enforcement off too.
- [`protected_rpc_kinds`](../reference/configuration.md#protected_rpc_kinds): further kinds to treat as protected.
- [`cancellable`](../../src/agent/action_evaluator.rs): on an allowance (`cancellable = true` in a
  [unit file's `[[rule]]`](../reference/unit-file.md)), the call it permits runs only with its gateway's `call:`
  mandate established here, registered so that a cancel stops it; this needs `compliance` as well, and a gateway
  in front that mints the mandate ([`gateway_mint_call_mandates`](../reference/configuration.md#gateway_mint_call_mandates),
  [mandates](mandates.md)). A door that cannot stop a running call refuses such a call by name, `door_cannot_stop`
  ([§110](../guide/deprecations.md)).
- [`stops_when_authority_lapses`](../../src/agent/rpc.rs): declare that an `rpc_rx` receiver stops a call when its
  authority lapses (it races `authority_lapsed()`); a cancellable rule's call is served only to a receiver that has.
- [`register_mcp_tool_unstoppable`](../../src/agent/mcp_handle.rs): register a tool whose handler hands its work to
  something it cannot stop (the wasm host's bridge uses it); a cancellable rule refuses calls to it.
- `test_c7_the_bypass_matrix_no_door_runs_revoked_work`, in [`src/lib_tests.rs`](../../src/lib_tests.rs): after a
  revocation, no door runs the work, counted by the handlers themselves.
- `a_members_direct_call_of_a_hosted_capability_is_decided_at_an_enforcing_provider`, in
  [`src/agent/hosted_capability_door_tests.rs`](../../src/agent/hosted_capability_door_tests.rs), and
  [`mycelium-wasm-host/tests/hosted_capability_enforcement.rs`](../../mycelium-wasm-host/tests/hosted_capability_enforcement.rs):
  a hosted capability at an enforcing provider — a member's direct call decided, and `/mcp` through the bridge
  decided once, as the client, counted by the component's own invocation log.
- `a_revoked_mandate_runs_no_llm_backend`, in
  [`src/agent/llm_door_tests.rs`](../../src/agent/llm_door_tests.rs): the same question at the built-in
  `llm.invoke` provider, counted by the backend — in its own suite because the matrix is built without `llm`.

## See it work

The [example index](../../examples/README.md#the-capability-matrix) lists
[`authority_drain`](../../examples/README.md#the-capability-matrix): a node with provider enforcement on serves a
tool, the authority is revoked, and the node's own records give the time to the last admitted call and to the last
confirmed stop, checked against the class's bound. CI runs it.

## What it guarantees, and what it does not

- **Rule:** [`provider.enforcement`](../reference/rule-catalogue.md#providerenforcement) — a permit, or a refusal:
  the action preflight's (a deny, authority not established, evidence not recorded), `no_evaluator`, `caller_context_refused`, `malformed_call` (a tool call that is
  not JSON or names no tool, an `llm.invoke` call that names no prompt skill, or a kind under `cap.invoke/` that
  names no capability or whose JSON payload repeats an object key), `resource_unnamed`, `resource_not_here`, `resource_not_served`, `at_capacity`, `call_mandate_not_established` (a
  cancellable rule permitted the call and its gateway's `call:` mandate is not established here, or its term is
  already revoked — refused under any rule: *authority not established*, with the stable cause in `data.cause`
  (`revoked`, `barred`, `no_call_mandate`, `other_envelope`, …; the list is in §104), the sentence in `data.found`,
  `execution: none` on the record, the provider's own use of a grant the call presented given back (the gateway
  that claimed the grant keeps it spent, §104), and counted in
  `mycelium_provider_call_mandate_refusals_total{cause}`) or `mandate_lapsed_before_run` (the
  preflight permitted on an established mandate and the re-assessment that registers the work no longer finds it
  established, so the call is refused rather than run unregistered; it answers as
  *authority not established*, `data.detail` `mandate_lapsed_before_run`, or, where the mandate was revoked in between, as a revoked mandate is
  answered at the preflight: `action_denied`, `data.detail` `mandate_revoked`; and the evidence journal records that
  nothing ran, `execution: none`, beside the permit, as it does after an `at_capacity` refusal of a permit; under a
  seat claim that window can be a consensus round long). The catalogue's `mandate_lapsed_before_run` is the wire
  `detail` under the reason `authority_not_established`, except for a revocation. With
  enforcement off no authority is checked; an attached cohort budget still verifies the caller context and admits by
  cohort.
- **Guarantee:** [`prov.enforcement`](../reference/guarantee-catalogue.md#prov.enforcement).
- **A provider promises its enforcement before it advertises work, and a gateway sends only on that promise.** Every
  advertisement a gateway can dispatch to (a tool's `tools/{name}/{node}`, a capability's `cap/{node}/…`) is preceded
  by the provider's `sys/caller-context/{node}` marker (#794), which the provider re-asserts every 60 s so a member's
  tombstone of it lapses within a period (#804's review); a gateway passes over a provider whose marker it
  does not hold yet, since gossip may deliver the two keys in either order, and the client is answered the door's "no
  provider" rather than `-32021` (#802; [gateway caller identity](gateway-caller-identity.md), §115).
- **Not built:** the check-then-act window between the check and the effect is narrowed and stated, not eliminated
  ([what-is-proven § the check-then-act window](../operations/what-is-proven.md#check-then-act-window)): a revocation
  before the work is registered refuses it, one after is the sweep's to stop; a provider
  that does not turn enforcement on checks no authority, whatever the gateway did, and one that turns it on with no
  evaluator refuses every protected call (`no_evaluator`).
- **`llm.invoke` at the built-in provider** (since 2.41, [§105](../guide/deprecations.md#105-an-enforcing-provider-applies-its-rules-to-llminvoke-at-the-built-in-llm-door-2410-781s-review-f1);
  [ledger](../operations/what-is-proven.md#llm-door-not-checked-at-provider)). The call is decided on the prompt
  skill its **payload** names — operation `llm.invoke`, resource `prompt:{ns}/{name}@{provider}`, arguments
  `{"input", "context"}`, as the gateway's LLM doors decide it — never on the envelope's claim, so a member's own
  call is decided too. A refusal keeps the door's shape, `{"error": reason, "detail": sentence}`, with `code` and
  `data` beside them; the gateway's `/gateway/llm/call` answers it `403` (`429` for `at_capacity`) and
  `/gateway/llm/stream` as an error event. The backend call is raced against the call's authority: a lapse or a
  cancel drops it and answers `cancelled`, which the gateway answers `409` — a stop, not a refusal of authority.
  The provider's caller-context refusal at this door carries no `data` and is still `502` at the gateway.
- **Not stopped, at that door:** work a model endpoint has already begun when the backend's future is dropped (it
  may finish generating), and anything a custom `LlmBackend` runs on a task of its own.
- **A hosted capability, `cap.invoke/{ns}/{name}`** (2.41.0, [§108](../guide/deprecations.md#108-an-enforcing-provider-decides-a-hosted-capabilitys-kind-capinvokensname-2410-the-decision-of-2026-11-14);
  [ledger](../operations/what-is-proven.md#hosted-capability-decided-at-provider)). A hosted WASM component is
  served on this kind, and a member's direct `rpc_call` of it is decided before the component runs — on the
  capability the **kind** names, never the envelope's claim:

  | Namespace | Operation | Resource | Arguments |
  |---|---|---|---|
  | `tool` | `tools/call` | `tool:{name}@{provider}` | the payload as JSON |
  | any other | `cap.invoke` | `cap:{ns}/{name}@{provider}` | the payload as JSON |

  A `tool/{name}` component is also the MCP tool `{name}`, so the first row is what the MCP tool loop decides for
  the same component: one rule, and one mandate's arguments digest, cover both doors (a mandate bound at the MCP
  door's digest is established on a direct call of the same tool and arguments, and not of others: tested). At the
  MCP door the tool is handed the value that was decided on — `{}` for an `mcp.invoke` with no `arguments` member; at the direct
  door the component is handed the payload's bytes, so a JSON payload that repeats an object key is refused
  `malformed_call`. A payload that is not JSON is
  carried as `{"payload_b64": …}`. The principal is `node:{sender}` for a member's own call, sent as the member
  ([`key-less-principal-is-bound-to-its-gateway`](../operations/what-is-proven.md#key-less-principal-is-bound-to-its-gateway) bounds what a rule for a key-less client proves against a member that frames an envelope). The wasm host's MCP
  bridge hands an admitted tool call to its component inside the process, so `/mcp` → tool → component is decided
  once at the provider, as the client; no call "from this node" is exempt, and a frame that names the provider as
  its sender is decided as `node:{provider}`, or refused before that under `[tls]` where nothing shows that the provider sent it. A cohort budget counts these calls, with enforcement off too.
- **What a stopped call is answered.** Once the authority has asked a running `skill.invoke`, `mcp.invoke` or `llm.invoke` to
  stop, its caller is answered `cancelled`, whatever the receiver replies then, a result it finished meanwhile included; the
  caller's gateway records `unknown`. The reply of a hosted capability (`cap.invoke/…`) and of a registered door kind passes
  as it is, since its form is its own: it can read as a completed call although the authority had lapsed.
- **Not established, for a hosted capability:** a JSON payload of exactly the shape `{"payload_b64": "<base64>"}`
  and the non-JSON bytes it encodes derive the same arguments, and JSON texts RFC 8785 writes alike (`1`, `1.0`
  and `1e0`; two key orders; two decimals that round to one double, `0.1` and `0.1000000000000000055`) share a digest by design while the component is handed the bytes as sent; the
  payload carries no causal fields, so the exposure policy reads a direct call as a root; a
  capability whose namespace or name holds `@` is refused `malformed_call` at an enforcing provider; and a
  component's own `mesh.emit` of a `cap.invoke/…` kind its host listed is a member's call like any other —
  decided at the provider that receives it as `node:{the emitting node}`; under `[tls]` it is refused before that, since
  [nothing shows that the node called](../guide/09-security.md#whose-call-it-is). `wire-check`'s authority overlay reads
  an edge to a hosted component as this door decides it — `cap.invoke` on `cap:{ns}/{name}`, for the calling node
  — since 2026-11-18 ([ledger](../operations/what-is-proven.md#wire-check-reads-a-hosted-edge-as-its-provider-decides)).
- **Not built: two receivers no decision is made at** (#785's review, 2026-11-14):
  1. **`bulk_serve`** — its handler runs with no caller context and no check, even for a kind in
     `protected_rpc_kinds` or a hosted capability's; members only, and a bypass only where an application serves
     a protected kind over bulk (the wasm host serves none that way)
     ([ledger](../operations/what-is-proven.md#bulk-serve-runs-no-provider-check));
  2. **a raw receiver** (`mesh().signal_rx` + `RpcRequest::from`) — it can verify the caller and has no public way to
     run the check ([ledger](../operations/what-is-proven.md#raw-receiver-cannot-run-provider-check)).
- **Not built, at the `llm.invoke` door:** a check waiting on a seat claim there is not under the bound the other
  four doors keep (`MAX_DEFERRED_CHECKS`, 64): each call has a task of its own and waits in it
  ([ledger](../operations/what-is-proven.md#llm-door-waiting-checks-unbounded)).
- **Not built, at that door:** a class or locality rule does not permit there (neither fact travels to a
  provider); `mycelium-reason`'s router reads a provider's refusal as a failed attempt and answers `exhausted`
  (`502`) when every provider refuses; and the door has no row in the C7 matrix itself (the matrix runs on CI's
  `compliance,a2a` line, which builds no `llm`).
- **Not built, for a cancellable rule:** a gateway mints a `call:` mandate only with `gateway_mint_call_mandates`
  on (off by default), and without it such a rule refuses every call it permits; a member's own unframed call
  carries none. A cancel reaches the provider by the cancel-forward (`sys.call-cancel.v1`, [§114](../guide/deprecations.md)):
  the provider holds the revocation, stops the work and answers its own class — `Stopped` only at a door whose agent
  promised to stop, and `NotRegistered` wherever it never registered the call: with enforcement off it registers
  nothing and holds nothing, and under a rule that is not cancellable a call whose `call:` slot did not establish
  runs unregistered and runs on after its cancel (#799's review, M1). **Refused by name** (`door_cannot_stop`, the door in `data.door`): the bridged MCP loop (`bridged_mcp`), the SDK
  serve stream (`sdk_serve`) for a subscriber that has not declared `stops_on_cancel`, a hosted component's kind through `rpc_rx` (`hosted_capability`) and a tool registered
  unstoppable (`unstoppable_mcp_tool`) — so a cancellable rule over any of them refuses every call. **The node's own
  stop** (I4's PR 3b, the maintainer's decision (C) of 2026-11-16; [§116](../guide/deprecations.md)): at the bridged
  loop and the SDK stream, a call whose authority lapses while it runs is no longer waited out — the requester is
  answered `cancelled` (`data.door` names the door), the server is sent `notifications/cancelled` or the subscriber a
  `cancel` event (a stream that said it reads them), and the other agent's late reply is discarded; the node
  promises nothing about the work there, so the stop is unconfirmed (`Unbounded`) unless an SDK subscriber that
  declared `stops_on_cancel` confirms it with `rpc/respond` `"stopped": true` — the only word a confirmed stop is
  recorded on. A declared subscriber is served a cancellable call; its late answers are counted
  (`rpc_serve_answered_after_lapse`), not refused (`GET /stats` `door_stops` counts the node's own stops). An
  `rpc_rx` receiver is refused one (`rpc_rx`) unless it declares that it stops when its call's authority lapses
  ([`stops_when_authority_lapses`](../../src/agent/rpc.rs)), and a declared receiver's late answers are counted
  (`rpc_rx_answered_after_lapse`), not refused ([ledger](../operations/what-is-proven.md#rpc-rx-cancellable-not-refused)); a
  revoked term under a rule that is not cancellable is best effort: a gateway
  that mints no `cm` for it cannot cancel it (a relay that takes `cm` out is refused `bad_signature`); a broader allowance listed first makes a cancellable rule inert ([§104](../guide/deprecations.md#104-a-cancellable-rule-requires-the-calls-call-mandate-at-the-provider-cm-in-the-caller-envelope-2410-identity-and-lifecycle-i4-pr-1b)).
- **Not built:** on the deferred-check path (a check settling a seat claim), a `withdrawn` refusal (the serve loop
  ended with the check in flight) and the *authority not established* answer to a check whose task panicked can follow
  a permit, and leave its `execution: attempted` alone in the journal: neither has the permit where it is made.
- **Evidence:** the ledger rows [after a revocation every door runs nothing](../operations/what-is-proven.md#revocation-every-door-runs-nothing)
  and [running work stops](../operations/what-is-proven.md#running-work-stops).

## Go deeper

- **Guide:** [21 § Presenting and enforcing a mandate at the gateway and the provider](../guide/21-mandates.md#presenting-and-enforcing-a-mandate-at-the-gateway-and-the-provider-2150);
  [20 § Enforcing somewhere else](../guide/20-authorising-actions.md#enforcing-somewhere-else-call-preflight-not-evaluate).
- **Runbook:** [confined fleet](../operations/confined-fleet.md), where providers are reachable only through their
  gateway and enforce anyway.
- **Design:** [`authority-at-execution.md`](../design/authority-at-execution.md).
- **Code:** [`src/agent/provider_enforcement.rs`](../../src/agent/provider_enforcement.rs) (`check`); the built-in LLM
  door, [`src/agent/llm.rs`](../../src/agent/llm.rs) (`handle_llm_invoke`).
