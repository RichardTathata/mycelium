# Gateway caller identity

## What it is

On every gateway dispatch the provider sees the [gateway caller](../guide/00-concepts.md#gateway-caller): the client
behind the call, qualified by the authority that issued its credential (`oidc:{issuer}/{subject}`,
`token:{issuer}/{name}`), the gateway acting for it, and the scopes granted for this request — never the gateway
node itself. Under `tls` the gateway signs that context as one statement, with its identity key, for one provider in its
fleet and over the request's payload. The provider verifies it against the keys it trusts for that gateway, admits it once and
refuses it when stale.

## When to use it, and when not

- **Use it when** a provider authorises callers by who they are (an allow-list, an evaluator rule), and those callers
  arrive through a gateway: listing the gateway node would admit every client behind it.
- **Not when** the mesh has no `tls` identity: the context is then exactly as strong as the frame's sender, honoured
  but not signed ([rbac § 7](../operations/rbac.md#7-gateway-caller-identity--who-a-provider-sees-behind-a-gateway-call)).

## Turn it on

It is on by default in a build with `gateway`; it is signed in a build with `tls` and a `[tls]` identity.

- There is no setting for it, and no way to turn it off: a gateway carries a caller context on every client call it
  dispatches, and sends only to a provider whose promise to enforce it — its `sys/caller-context/{node}` marker — the
  gateway holds. A configuration that asks for `gateway_caller_profile = "legacy"` is
  [refused at load](../reference/configuration.md#gateway_caller_profile).
- [`gateway_identity_issuer`](../reference/configuration.md#gateway_identity_issuer): the issuer that qualifies this
  gateway's token principals; without it, the gateway's node id, so two gateways never mint the same identity by
  accident. For gateways that share their tokens, set one name on each, and not a node's address: a provider takes such an issuer from that node alone.
- [`gateways`](../reference/configuration.md#gateways), on each node that serves calls: the ids of the nodes that may speak for a client, as in
  `gateways = ["10.0.0.10:8080"]`. It stands before the first `[table]` of the file. An empty list
  says that none may: right only where no client's call goes from one node to another. It needs `[tls]`.
- [`tls`](../reference/configuration.md#tls): the identity the context is signed with.
- In a provider, [`request_principal`](../../src/agent/gateway_caller.rs) reads the caller and
  [`request_authorized`](../../src/agent/gateway_caller.rs) (`compliance`) checks it against an allow-list.
- `forged_client_context_is_ignored_and_the_node_is_never_the_principal`, in
  [`src/agent/http/gateway_caller_tests.rs`](../../src/agent/http/gateway_caller_tests.rs).

## See it work

No runnable example exists: the [example index](../../examples/README.md#the-capability-matrix) has no row for it on
its own, and [`auditor_questions`](../../examples/README.md#the-capability-matrix) asks "who actually did this?" as
one of three questions. The end-to-end run is a test in
[`src/agent/http/gateway_caller_tests.rs`](../../src/agent/http/gateway_caller_tests.rs):
`authorized_callers_judges_the_client_not_the_gateway_node`. Every door that dispatches is driven by
`every_dispatching_door_carries_the_client_never_the_node`, beside it.

## What it guarantees, and what it does not

- **Guarantee:** [`gw.caller_profile`](../reference/guarantee-catalogue.md#gw.caller_profile) — a provider sees the
  gateway's client as the caller, attested by the gateway's identity; and
  [`prov.gateways_named`](../reference/guarantee-catalogue.md#prov.gateways_named) — only a node named as a gateway counts for a client.
- **No node speaks for another.** A provider refuses a context that names `node:{id}` and comes from any other node, a named gateway included.
- **Only a named gateway speaks for a client.** Any member can sign a caller context that names a client. A provider with `gateways` set takes one
  from the nodes on its list and refuses it from every other (`not_a_named_gateway`), before anything runs. The refusal names the node and the line to
  add. A node's own calls, and the clients of the provider's own gateway, need no entry.
  - **Without the list,** a provider with [provider enforcement](provider-enforcement.md) on refuses them all, since it decides by the caller's
    name; it says so at its start, and `mycelium doctor` before it. Any other provider takes the call, counts it and warns once for each node; its start and `mycelium doctor` say that it
    takes a client's name from any member.
  - **Who has to be on it:** each node whose gateway a client uses for work on this node, and a node that runs the
    [reason router](reason-router.md), which sends its clients' model calls on. The list is read at the start: restart the node after a change.
  - **See it:** `calls_from_unnamed_gateways` on `GET /stats` counts both, by node. The production profiles do not start without the list.
  - **Not covered: a gateway that is itself taken over.** It can name any client that does not sign its own calls. Take it off the list, or
    [remove it from the fleet](../operations/cert-rotation.md).
  - Tests: [`named_gateway_tests.rs`](../../src/agent/named_gateway_tests.rs).
- **Under `tls`, a statement is good for one call, at one provider, in one fleet.** The [signature](../reference/signatures.md#what-a-caller-envelope-signs)
  covers the principal, the gateway, the scopes, the issue time, the payload, an id, the provider it is made for, the kind of
  call and the resource the call claims. A member that relays a call cannot put it under another kind or resource
  (`bad_signature`), nor take out, put in or change the mandate, the gateway's `call:` mandate, the client's own signature or
  the user's exchanged token beside it. Another
  provider refuses it (`misaddressed`), the same one refuses it a second time (`replayed`), another fleet refuses it
  even under a key it trusts (`bad_signature`), and one that names no provider or carries no id is `malformed`. The first two are dropped without an
  answer and counted (`caller_envelopes_replayed` on `GET /stats`).
- **A token counts only from the gateway that checked it**, where its issuer is a node's id, as by default: a provider refuses
  `token:{node}/…` from any other node (`token_of_another_gateway`), before anything runs, whether that node is a named
  gateway or not. An issuer that is a name, `oidc:`, `federation:` and `anonymous` count from each named gateway. Tests:
  [`token_gateway_tests.rs`](../../src/agent/token_gateway_tests.rs). Refusals are counted by node (`calls_with_another_gateways_token` on `GET /stats`).
  **A gateway whose address can change needs a name** (`gateway_identity_issuer`): its tokens are called by its node id otherwise, and with the
  address each rule that names one stops matching, without an error.
- **If you write an evaluator,** compare the whole caller's name, byte for byte. Do not trim it or fold its case: a member could then write a name that
  is another one to these checks and the same one to yours.
- **The gateway sends only to a provider whose promise it has seen** (#802, [§115](../guide/deprecations.md)). The
  provider promises what it enforces by publishing its marker before it advertises work; the gateway judges only what
  it holds. Gossip can deliver a provider's `tools/` or `cap/` entry before its marker, so until the marker arrives
  that provider is not one to send to: every door that chooses a provider (`/mcp`, the grant door, `/a2a`, the LLM
  doors, the reason router's client routes, through `gateway_sends_to`) passes it over, and with none left answers its
  own "no provider" (`-32601 tool not found`, `skill not found`, `404 no_provider`), with `data.reason`
  `provider_not_promised` and the count passed over where the answer has a data field — the gateway promises only its
  answer; whether a client retries it is the client's (neither SDK does today);
  `tools/list` and the A2A agent card leave out what no such provider offers, so they agree with the calls. A target
  the client names (`/gateway/rpc/call`, `/gateway/scatter`, `/gateway/overlay/emit_reliable`, `rpc_call_as`) whose
  marker the gateway does not hold is refused `-32021` / HTTP `412 provider_without_caller_context`, naming it — not
  yet seen, or never (a provider from before the marker). No marker value says "does not enforce". Each node
  re-asserts its own marker every 60 s, so a member's tombstone of it hides the provider for at most one period (one
  stamped beyond `max_clock_drift_ms` ahead hides it until the wall clock catches up — detected as `kv_future_stamps`
  and by the self-owned tripwire, not prevented), and
  every choosing door counts the providers it passed over (`/stats` `providers_passed_over_unpromised`, by door).
  `/gateway/caps/resolve` lists providers whatever their marker, so a client that resolves there and names the target
  can still meet a transient `-32021`; a client that lists tools once during the gap can miss one. Tests:
  [`marker_race_tests.rs`](../../src/agent/http/marker_race_tests.rs).
- **Not built:** a provider that never publishes its marker is invisible at a choosing door, not named: its
  advertisement is held and its calls answered "no provider" (§115 says how an operator finds it).
- **Not built: a companion's own calls behind its HTTP routes name the node.** The tuple space, the blackboard, the
  wiki's ingest and the reason crate's blob fetch decide a client's request at the gateway's door, by its scope and,
  where one is configured, an exposure rule; the call they then make to their own primary, curator or blob holder is
  the companion's, in the gateway node's signed `node:{id}` envelope. That peer sees the gateway node, not the client.
  `GET /gateway/explain` and `POST /gateway/kv/quorum` ask their peers the same way. The wiki's curator
  decides again, on the gateway node: a `Membership::Allowlist` entry that names the gateway admits every client the
  route's scope lets through.
- **Not built: a raw emission before the marker arrives, and any bare frame under another node's name.** A mesh signal is not
  signed, and a bare frame carries no statement to check. A provider refuses a bare RPC-shaped frame from a gateway only
  while it holds that gateway's caller-context marker. Without it — not yet arrived, or deleted by a member until the
  gateway writes it back — it reads a frame a client sent through `/gateway/signal/emit` or `/gateway/shard/emit`
  (`mesh:write`) as the gateway node's own call. Any member can send such a frame under the name of a node whose marker promises no
  statement. Kinds the raw routes refuse are not affected by the first; the second reaches every kind.
- **Not built:** the gateway attests who its client is; it does not authenticate the client beyond the credential it
  presented, and the presented mandate rides beside the context, carried, not verified, until the provider verifies
  it ([rbac § 7](../operations/rbac.md#7-gateway-caller-identity--who-a-provider-sees-behind-a-gateway-call)).
- **A call refused `unknown_signer` is sent again.** A provider trusts a gateway's key by the gateway's certificate record. A
  call that comes straight from the gateway comes behind that record; one to a provider that has just joined can cross a third
  node and overtake it, and is refused before anything runs. The gateway sends the same signed envelope again, after waits of
  0.1, 0.2, 0.4, 0.8 and 1.6 s and as far as the call's own timeout allows. A provider that knows the key by then serves the
  call; one that takes longer does not, and the caller gets the refusal.
  - **It never runs twice:** the provider admits an envelope once. The gateway hears the answers to every copy, and the first
    that is not this refusal is the call's. A copy that is never answered makes the outcome unknown (a timeout).
  - **A cancelled call is not sent again**, its caller is answered `cancelled_before_sent`, and its cancel is sent on until the provider knows the key and acts on it.
  - **A refusal repeated for every copy is believed**, as one refusal of a call sent once is. It is the answer for a key the
    gateway revoked, too. At `/mcp` it gives back a grant the call presented, so a provider that ran the call and answered
    every copy this way could be presented the grant again.
  - Tests: `a_gateways_first_call_to_a_provider_that_has_just_joined_is_served`,
    `a_call_refused_for_an_unknown_signer_is_sent_again_and_never_run_twice` and
    `a_call_sent_again_takes_the_first_real_answer_within_its_own_timeout`, in
    [`src/agent/fleet_profile_tests.rs`](../../src/agent/fleet_profile_tests.rs);
    `a_cancelled_call_is_not_sent_again_and_its_cancel_is`, in
    [`src/agent/call_cancel_tests.rs`](../../src/agent/call_cancel_tests.rs).
- **Not built:** a provider does not tell a key it has not learned from one the gateway revoked.
- **Evidence:** the ledger row
  [a gateway caller envelope is served once, at its provider](../operations/what-is-proven.md#gateway-caller-envelope-served-once-provider).

## Go deeper

- **Guide:** [20, authorising actions](../guide/20-authorising-actions.md), where the principal is what a rule names.
- **Runbook:** [rbac § 7, Gateway caller identity](../operations/rbac.md#7-gateway-caller-identity--who-a-provider-sees-behind-a-gateway-call).
- **Design:** item 7 of [`plans/v3-contracts-axis.md`](../plans/v3-contracts-axis.md) §6.4, D27.
- **Code:** [`src/agent/gateway_caller.rs`](../../src/agent/gateway_caller.rs) ([`GatewayCaller`](../../src/agent/gateway_caller.rs),
  `attest`, `verify`).
