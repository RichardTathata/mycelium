# A2A interoperability

## What it is

In a build with `a2a`, the gateway serves the Agent-to-Agent protocol: an
[AgentCard](../guide/00-concepts.md#a2a-agent-card) at `/.well-known/agent-card.json`, built live from the fleet's
advertised capabilities, and JSON-RPC task dispatch at `/a2a` in the 1.0 and 0.3 shapes. An external agent framework
discovers the fleet's skills from the card and calls them as A2A tasks, unmodified. Every send runs the same doors —
the federation edge, the action evaluator, the presented mandate, the evidence record — and a task answers only the
identity that created it.

## When to use it, and when not

- **Use it when** an agent built on an A2A client (Strands Agents' `a2a-sdk`, LangChain over A2A) should reach the
  fleet's skills without a Mycelium SDK, from a node you build with `a2a`.
- **Not when** the route must be closed by a bearer: `/a2a` admits an anonymous caller and drops a bearer's scopes,
  so it is gated by an evaluator that denies anonymous principals, not by a token.

## Turn it on

Build with `a2a` (it implies `gateway`), give the node an `http_port`, and mount the routes — from configuration with
`gateway_a2a = true`, or in code with `with_a2a`. The published `mycelium` binary is built with `a2a` and serves A2A
only when its configuration sets the switch; off by default. A stock `a2a-sdk` client names no skill, so such a node
names its default with `gateway_a2a_default_skill`. The published `mycelium-stem` is built without `a2a`, so
it refuses the switch at start. The `skillrunner` binary mounts the routes when built with `--features a2a` and its
node has an `http_port` — its default features exclude `a2a`, and it is not published.

- [`gateway_a2a`](../reference/configuration.md#gateway_a2a) (`GOSSIP_GATEWAY_A2A`): `start()` mounts the card and
  `/a2a` as `with_a2a` does, once. Off by default; `validate()` refuses it without an `http_port`, and a build without
  `a2a` refuses it at start by name rather than accept it and serve nothing. `mycelium doctor` reads it as `start()`
  would: the warning below, and `a2a.admission` applicable.
- [`with_a2a`](../../src/agent/mod.rs): the same mount in code; beside the switch, or called twice, it mounts nothing
  more.
- [`http_port`](../reference/configuration.md#http_port): the gateway that serves them.
- [`gateway_a2a_default_skill`](../reference/configuration.md#gateway_a2a_default_skill)
  (`GOSSIP_GATEWAY_A2A_DEFAULT_SKILL`): the skill (`"ns/name"`) a message that names no `metadata.skillId` reaches —
  what a stock `a2a-sdk` client sends; without a default such a message is refused `-32602`. A message that names a
  skill still reaches that one, and the card states the default. `start()` refuses it by name where `/a2a` is not
  served (neither `gateway_a2a` nor `with_a2a`), where `ns` or `name` is not one key segment or is padded with whitespace, beside a different
  default set in code, and in a build without `a2a`; `mycelium doctor` says the same. The card names the default
  whether or not a provider serves that skill; a message sent to it while none does is refused as an unserved named
  skill would be. `mycelium doctor` builds the node from its file alone, so a node that mounts `/a2a` in code
  (`with_a2a`) and sets only the field is reported "not served" there, though its `start()` accepts it.
- [`with_a2a_default_skill`](../../src/agent/mod.rs): the same default in code. Beside the field it must name the same
  skill, or the start is refused.
- [`with_action_evaluator`](../../src/agent/mod.rs), or [`[authority]`](declared-authority.md) for a node built from
  configuration: what decides each send; deny anonymous principals there to close the route
  ([authorising actions](action-authorisation.md)). Mounted without one, `start()` warns once.
- `a2a_is_anonymous_dispatch_whatever_bearer_is_configured`, `the_a2a_switch_mounts_the_card_and_a2a_at_start`,
  `the_a2a_switch_in_a_build_without_a2a_refuses_the_start`, `the_a2a_default_skill_field_reaches_its_skill_through_start`,
  `the_a2a_default_skill_field_is_refused_by_name_where_it_would_do_nothing` and
  `the_a2a_default_skill_in_a_build_without_a2a_refuses_the_start`, in [`src/lib_tests.rs`](../../src/lib_tests.rs).

## See it work

[`two_doors`](../../examples/README.md#the-capability-matrix) in the [example index](../../examples/README.md#the-capability-matrix), which is
[one kitchen, two doors](../examples/two-doors.md): one rule decides who may use a skill at this door, where no token is
asked for, and a tool at the MCP door. CI runs it, and CI's `a2a-sdk` job
drives the published client library against an example node built with `a2a` that mounts `/a2a` and names its
default skill from configuration ([`a2a_sdk_node.rs`](../../examples/a2a_sdk_node.rs)). [`a2a_langchain`](../../examples/README.md#the-capability-matrix)
is a manual run with a real model.

## What it guarantees, and what it does not

- **Rule:** [`a2a.admission`](../reference/rule-catalogue.md#a2aadmission) — an absent credential is anonymous and a
  present bearer's scopes are dropped; the action preflight decides the rest.
- **Guarantee:** [`a2a.admission`](../reference/guarantee-catalogue.md#a2a.admission) — `/a2a` is not anonymous skill
  dispatch, which holds only with an evaluator that denies anonymous principals.
- **`tasks/cancel` revokes the task's call before it removes the task** (identity-and-lifecycle I4,
  [§114](../guide/deprecations.md)): on a gateway that mints `call:` mandates, the call's term is revoked and
  recorded on disk before `canceled` is answered, then forwarded to the provider; only the task's creator can cancel
  it, and a cancelled task stays cancelled; a pre-0.2 re-send of a pending task is answered the pending task and
  starts no second call. The answer says what the gateway did, never that the provider stopped —
  that is `GossipAgent::cancel_call`'s receipt and `GET /stats` `call_cancel_receipts`. **After the gateway has restarted**
  the creator can still cancel, under `[persistence]` ([mandates](mandates.md)); a caller without an identity cannot.
- **A call withdrawn while it runs is an error, not a result.** When a call's authority lapses, by a cancel or by its caller's
  mandate, before the skill has answered, the send is answered `-32003` with the reason `cancelled`: some or all of the work
  may have been done. A stream ends `failed`, naming it. A skill that ignores the stop, or finishes just after the lapse, is
  answered so too, and its result is not passed on.
- **`canceled` never says that the work did not complete.** It says that the cancel is recorded and that no result comes. If the
  skill still runs when the cancel is recorded, the task is `canceled` at once, and the skill may run on. If the send has ended
  before that, the task is `canceled` only where the provider confirms that the work has ended after it was asked to stop;
  where the skill's answer came and the provider says that the work had already ended by itself, it is `completed`; else the
  cancel's outcome is unknown, as below.
- **A cancel's answer is bounded** (identity-and-lifecycle §9 O17, [§231](../guide/deprecations.md#231-a-cancels-answer-is-bounded-past-the-bound-it-is-delivery_unknown-and-notificationscancelled-answers-at-once-2440-identity-and-lifecycle-9-o17)): the revocation's durable write and the
  decision of a parked send run on a task of their own, and the request waits for them at most
  [`cancel_answer_timeout_ms`](../reference/configuration.md#cancel_answer_timeout_ms) (default 5 s), counted from its
  arrival. Past it — and inside it where the outcome is not known here: a lost or forgotten forward answer, a write
  whose task ended without an answer — the answer is a JSON-RPC **result**: the task as it stands (`submitted` or
  `working`; in 1.0 `TASK_STATE_SUBMITTED` or `TASK_STATE_WORKING`; never `canceled`) with `metadata.mycelium.cancel = "delivery_unknown"` on it, in every generation — told from a refused
  write's `-32603` **error** by structure, never by text — and the write runs on to its apply and gossip. A repeat
  cancel of the task joins the write in flight (no second write) and, once it has settled, answers the final state:
  `canceled`, or the `-32603` refusal; a repeat after the refusal writes afresh. Counted in `GET /stats`
  `call_cancel_forwards` (`door_answers_delivery_unknown`, `door_writes_joined`) and
  `mycelium_gateway_cancel_answers_delivery_unknown_total`.
- **A cancelled task has one reading** (engineering review ER26, [§208](../guide/deprecations.md)): the task's
  record becomes `canceled` and stays until the task table's five-minute expiry, so `tasks/get` reads `canceled`, a
  second cancel answers `canceled`, and the task's own send — unary or streamed — is answered what the record says
  when it ends: `canceled` (a stream's terminal status, `final`) where the cancel won, never `completed` with the
  stop's text. A send whose answer arrives while a cancel is being recorded waits until no cancel of the task is
  deciding, then is answered exactly what the record says: the provider's `not_running` to the term's first forward
  makes it `completed`, with the call's result, and the cancel answers *"task already completed"* — a repeated
  cancel's `not_running`, and a provider's `forgotten` (it no longer keeps the stop's record), are not known, never a
  completion (#956, [§211](../guide/deprecations.md)); where the record is still pending — a cancel
  the disk refused, or a forward whose answer is not known — the send answers `-32603` and the task is kept for a
  second cancel; the cancel answers `-32603` only for the refused write, and delivery-unknown for the unknown answer
  (§9 O17); nothing reads `completed`. Two cancels of one task answer the same. A stream records
  `working` and `input-required` before it says them, so a `tasks/get` after the event reads the same state. `working`
  is said once, 100 ms on, unless the task was waiting for a grant by then, and again when that is answered. A unary
  send's task reads `submitted` until it ends. In `mycelium-py` and `mycelium-ts`, `A2aClient.send` raises
  `TaskCanceledError` for a cancelled task.
- **A non-blocking send is refused by name** (decision D13): a task here is complete when its send returns, so
  `configuration.blocking: false` and `configuration.returnImmediately: true` are refused `-32004`, before anything
  runs; use `message/stream` or `SendStreamingMessage` to follow a task while it runs.
- **Not built:** `/a2a` on the published stem — it is built without `a2a` by decision (2026-11-09), so it refuses
  `gateway_a2a` and `gateway_a2a_default_skill` at start; the card is public on a credentialed node; the pre-0.2
  methods and the old card path, announced in 2.35.0 for one release
  ([deprecations §46](../guide/deprecations.md#46-a-current-a2a-client-reaches-a2a-the-card-at-agent-cardjson-the-10-and-03-methods-a-skill-in-metadataskillid-2350-post-360-plan-row-n)),
  are still served; push notifications are not served (a send's `configuration.pushNotificationConfig` is not
  read); a non-blocking send (refused, above).
- **Evidence:** the ledger row
  [an unmodified A2A client reaches a node's skills](../operations/what-is-proven.md#unmodified-a2a-client-reaches-node-s).

### Check that nobody gets in without a name

`/mcp` asks for the right `mcp:invoke`. `/a2a` has **no such floor**: a caller without an `Authorization` header is anonymous, and a
token that you configured only identifies the callers who send it. Without an evaluator, an anonymous caller reaches the skill. One of
three things refuses it:

- an `ActionEvaluator` whose policy refuses anonymous callers (`with_action_evaluator`),
- a [federation edge](federation.md), for calls that carry a partner's credential; it does not refuse a call without one,
- a proxy in front, which refuses requests without a credential before they reach the node.

Then try it. Send a `tasks/send` without a credential, and name a real skill from `/.well-known/agent-card.json`. It must be refused,
and the skill must not have run. Naming a prompt skill proves nothing, since that is refused with `-32001` in any case, and neither
does an unknown method, which gets `-32601`. The node warns at start when `/a2a` is mounted without an evaluator.
[Two doors](../examples/two-doors.md) shows the refusal.

### What a message becomes

A message can still name a skill, in `metadata.skillId` (the message's or the request's); without a default,
one that names none is refused `-32602`. The first part is the skill's input — its text, or its `data`
re-serialised as compact JSON (keys in sorted order; an integer beyond 64 bits, or a decimal, goes through an `f64`
and may be rounded — send exact values as text). A mandate's possession proof digests `{"text": <that input>}`, so a holder sending a `data` part
signs over the re-serialised form. A mandate and an operation id go in the request's `metadata._meta`. Each message is its own task, complete
when the send returns: a message naming a `taskId` is refused `-32004`.

## Go deeper

- **Guide:** [give agents tools, and let agents call each other](../develop/tools-and-agents.md);
  [20 § The other door](../guide/20-authorising-actions.md#the-other-door-and-why-it-is-the-one-that-matters).
- **Runbook:** [before go-live](../operate/before-go-live.md), where `/a2a`'s exposure is stated.
- **Design:** no design record; row N of the [post-360 plan](../plans/post-360-hardening.md) is the record of the
  current protocol versions.
- **Code:** [`src/agent/a2a.rs`](../../src/agent/a2a.rs) (the card, the methods, `dispatch_send`).
