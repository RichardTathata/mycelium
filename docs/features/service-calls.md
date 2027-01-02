# Service calls: RPC, scatter-gather and bulk

## What it is

Three ways for one node to call another by kind, over the [signal mesh](signal-mesh.md). An RPC (`rpc_call`) sends
an Individual-scoped request to one node and waits for its reply on `rpc.result`, or for the target's refusal, or returns `Timeout`; the payload
rides in the signal frame. A request with a connected writer to its target is never dropped on that writer's full
queue: it waits for room there, up to the call's timeout, and a request no queue took by then is `NotSent` — nothing
left the node (#864, [below](#a-request-the-node-could-not-send)). One without such a writer goes through a shard, whose
hand-off can still drop it. Scatter-gather (`scatter_gather`) sends the same request to several nodes at once and
returns as soon as `min_ok` of them have replied, or `InsufficientReplies`. A bulk call (`bulk_call`) is for a payload
too large to put in a frame: the caller stages it at `GET /bulk/{id}` on its own gateway and sends only a ticket, and
the responder fetches the bytes from the caller over HTTP — or over HTTPS when the caller's gateway serves TLS,
verifying the caller's certificate — and replies on `bulk.result`. A serve loop's receiver is registered before
`rpc_rx`, `bulk_serve` or a scatter handler returns, so a request that arrives straight after is served.

## When to use it, and when not

- **Use it when** a node needs an answer from a provider it has already resolved — by
  [capability](capability-discovery.md) or by id — and can wait for it.
- **Not when** the request must survive the target being down (that is the [mailbox](mailbox.md)); and not when the
  answer must be exactly-once at a destination: a `Timeout` is unknown, never a negative, so retry only what the
  provider can deduplicate ([destination commit](destination-commit.md)).

## Turn it on

This feature is turned on in code, through `agent.service()`.

- [`rpc_call_when_free`](../../src/agent/service_handle.rs): `rpc_call`, sent again while the target answers `Busy`: after 100 ms, doubling to a second,
  until `timeout`. It ends as `Busy`, not run, if the target was full every time; as `Timeout`, unknown, only if the last copy sent had no answer in
  the time left. Rust only: neither SDK has it, and a client of the gateway waits and sends again itself.
- [`rpc_call`](../../src/agent/service_handle.rs) and, on the provider, [`rpc_rx`](../../src/agent/service_handle.rs)
  with [`rpc_respond`](../../src/agent/service_handle.rs); [`rpc_call_with_mandate`](../../src/agent/service_handle.rs)
  carries a [mandate](mandates.md) the provider can verify, and returns `ContextTooLarge` when the envelope would not
  fit.
- [`stops_when_authority_lapses`](../../src/agent/rpc.rs), on an `rpc_rx` receiver: the receiver declares that its
  loop races `authority_lapsed()` and ends a call whose authority lapsed. At an enforcing provider a call under a
  cancellable rule is served only to a receiver that has declared it, and refused `door_cannot_stop` otherwise
  ([provider enforcement](provider-enforcement.md); [§110](../guide/deprecations.md)). Its stop is recorded as
  confirmed — its own promise — even when the node counts its answer as late (`rpc_rx_answered_after_lapse`). What it
  answers after the lapse is sent as it is, but for `skill.invoke`, `mcp.invoke` and `llm.invoke`: there the caller is
  answered `cancelled`.
- On the SDK serve stream, `GET /gateway/rpc/serve/{kind}?stops_on_cancel=true` (`rpc_serve(kind, stops_on_cancel=True)`,
  `rpcServe(kind, { stopsOnCancel: true })`): the subscriber declares that it stops a call on its `cancel` event — its
  own promise, as `stops_when_authority_lapses` is a receiver's — and is then served a call under a cancellable rule.
  When a streamed call's authority lapses the node stops waiting: the requester is answered `cancelled`, a stream that
  reads them (`cancel_events=true`, which both SDKs send) gets a `cancel` event naming the request (the request's
  `cancelled` / `signal`), and a later answer is discarded (`{"ok": true, "cancelled": true}`). The subscriber's
  `POST /gateway/rpc/respond` with `"stopped": true` and its `stream` (`rpc_confirm_stopped`, `rpcConfirmStopped`) is the
  only thing a confirmed stop is recorded on, and only for that stream's own work — each stream is named at subscribe
  (`Mycelium-Serve-Stream`, `stream` in its events); `409 not_cancelled`, `stream_required` or `not_your_stream`
  otherwise. The SDKs refuse to confirm, client side (`CancelNotReceivedError`), unless the request's stream received
  its `cancel` event
  ([provider enforcement](provider-enforcement.md); [§116](../guide/deprecations.md)). A declaring SDK stream is read
  beside its caller without pause, so a cancel is never stuck behind requests; the node hands it at most 256 requests
  it has not ended (`read_ahead`), so a busy worker's backlog still reaches the node's admission. Stream names are
  128 random bits.
- [`scatter_gather`](../../src/agent/service_handle.rs): the targets, the kind, the payload, a timeout and `min_ok`. Any
  result counts toward `min_ok`, and a [refusal](#a-request-the-node-could-not-send) does not. **Except for `mcp.invoke` and `llm.invoke`**: the tool loop and the
  built-in model provider word theirs in an ordinary reply, which counts, so look for an `error` in it. A target listed twice is called twice and can
  count twice; with `min_ok = 0` it returns at the first reply, or, if none comes, `Ok` of nothing once every call has
  timed out.
- [`bulk_call`](../../src/agent/service_handle.rs) and [`bulk_serve`](../../src/agent/service_handle.rs) (`bulk_serve`
  needs `gateway`): the caller
  needs an `http_port`, or `NoHttpPort`; a payload over
  [`max_bulk_payload_bytes`](../reference/configuration.md#max_bulk_payload_bytes) (64 MiB by default) is refused before
  it is staged, and a responder refuses a fetch over its own cap. Under
  [`gateway_tls`](../reference/configuration.md#gateway_tls) the fetch is verified against `bulk_ca_pem_path`, or the
  fleet CA from `[tls]`; a gateway serving an operator's certificate (`cert_pem_path`) without `bulk_ca_pem_path`
  refuses the start, and one that `bulk_ca_pem_path` does not verify is refused too. An application serving `/bulk/{id}` from its own server
  calls `set_bulk_serving_port`, `set_bulk_serving_https` and `bulk_staging_get`.
- Over HTTP: `POST /gateway/rpc/call` and `POST /gateway/scatter` under `mesh:write`, and an SDK provider's serve stream
  `GET /gateway/rpc/serve/{kind}` with `POST /gateway/rpc/respond` under `mesh:serve` — scopes checked only in a build
  with `compliance` (the published node has it). On the two call routes:
  - a protected kind — `mcp.invoke`, `skill.invoke`, `llm.invoke` and any listed in `protected_rpc_kinds` — is refused
    `403 protected_kind` in every build, so those go through the doors that decide them;
  - a companion's kind (`tuple.…`, `blackboard.…`, `wiki.…`) needs that companion's family scope as well (external
    review R1, under `compliance`);
  - a companion's door kind — a tuple take, a board claim — runs that door's
    [exposure](exposure-policy.md) decision first, when this node hosts the companion (row Y11);
  - a scatter's `targets` must all be node addresses, at least one: a bad entry or an empty list is
    `400 invalid_targets` naming each bad entry, and a `min_ok` above the number of targets `400 min_ok_unreachable`,
    before the door decides or anything is sent (engineering review ER44).

  The serve stream refuses the built-in protected kinds, the reply kinds `rpc.result` and `bulk.result` and the
  substrate's own kinds (`consensus.*`, `sys.*`, `invoke.bulk`) (`403 protected_kind`), and any kind a receiver on this node
  already serves (`403 served_in_process`); a kind the operator added to `protected_rpc_kinds` can still be served
  there. Neither SDK has a bulk verb.
  - **a reply kind is not sent through a raw route**: `rpc.result` and `bulk.result` are refused
    `403 protected_kind` on all six, and so are the substrate's own kinds (`sys.explain`, `sys.replica-sync.v1`, `sys.call-cancel.v1`, `sys.route-ask.v1`,
    the `consensus.*` kinds; [deprecations §103](../guide/deprecations.md)). A reply is claimed on its correlation
    nonce and its sender, so a client that could emit `rpc.result` from a provider's gateway — having read the
    nonce from a tap on the request's kind — answered in the provider's place
    (`a_tapped_nonce_forges_no_rpc_reply`). A served request is answered through `rpc/respond`, bound to the
    stream that delivered it. **Not built:** a tap on an ordinary RPC kind still shows each request's nonce, caller
    envelope and mandate; list a kind whose calls carry authority in `protected_rpc_kinds`. A member, which
    writes its own sender, can still answer another member's call; and a reply to `MeshHandle::request` — a result
    kind the application names, claimed on the nonce with no sender check — can still be forged by a gateway
    client that taps the request and emits the result ([rbac](../operations/rbac.md));
  - **a bulk call has no gateway door**: `invoke.bulk`, its ticket, is refused on every door that takes a kind.
    The ticket's nonce is the credential for the payload staged at the public `GET /bulk/{nonce}`, so a
    `mesh:read` tap on the responder's gateway read each bulk request's payload
    (`a_tapped_bulk_ticket_fetches_no_payload`). `bulk_call` and `bulk_serve` are a member's.
- `test_rpc_round_trip`, in [`src/agent/rpc.rs`](../../src/agent/rpc.rs).

## See it work

No runnable example exists: the [example index](../../examples/README.md#the-capability-matrix) has no row for service
calls on their own; every example that calls a provider uses them. The end-to-end runs are tests:
`scatter_gather_two_of_two`, in [`src/agent/scatter.rs`](../../src/agent/scatter.rs) (a provider's reply gathered, its
payload and its node checked), and
`a_bulk_call_completes_between_two_gateway_tls_nodes` and `a_bulk_call_over_the_cap_is_refused_before_it_is_staged`, in
[`src/agent/bulk.rs`](../../src/agent/bulk.rs).

## What it guarantees, and what it does not

### A request the node could not send

<a id="a-request-the-node-could-not-send"></a>A node's own RPC request (`rpc_call`, `rpc_call_with_mandate`, every
gateway door's dispatch) goes **to the target's data writer directly, waiting for room** when that writer's queue is
full — behind the node's own gossip, as when a gateway's mints flood it — rather than through a gossip shard whose
hand-off drops a frame on a full writer queue. Only the caller's task waits, and only up to its own timeout. Without a
live writer to the target holding a connected socket (a target reached by relays, a first contact, or a writer in its
reconnect backoff, which drops what it takes) the request goes through a shard as before, counted.

- **`RpcError::NotSent`** — no queue toward the target took the request before the timeout. Nothing left this node, so
  nothing ran at the target: a negative. At the gateway's doors it is
  **`not_sent`**: JSON-RPC **`-32028`** at `/mcp` and `/a2a`, HTTP **`503`** with `"error": "not_sent"` at the raw
  routes (`/gateway/rpc`, `/gateway/llm/call`); the reliable-emit route answers `{"ack": "timeout"}` (unacknowledged,
  never a false negative). At `/mcp`, `/a2a` and the LLM doors (`/gateway/llm/call` and its stream) a grant's use
  the door claimed is given back (`deprecations.md` §181 for the LLM doors); a minted call's `call:` term is revoked on
  disk, as for a call cancelled before it was sent. The raw routes (`/gateway/rpc/call`, scatter, the overlay's
  reliable emit) run a preflight only for a registered door kind (`door::decide_raw`); where that decision claimed a
  grant's use, it is given back on this refusal too — at a scatter only when every target was refused before sending
  (§181).
- **`Refused`** — the target's node refused the call, and says why: `reason`, a stable name such as `not_a_named_gateway` or `action_denied`, a sentence, and
  perhaps `data`. Nothing ran; only a call whose authority ended while it ran, `cancelled`, may have done some or all of its work
  (`Refusal::may_have_run`). The refusal has a signal kind of its own, so what an application answers is always its result, also where it looks like one.
  An application refuses with [`rpc_refuse`](../../src/agent/service_handle.rs). At `/gateway/rpc/call` and the reliable emit it is HTTP **`403`**,
  `{"ok": false, "error": "refused_by_provider", "reason", "detail", "data"}`, and **`409`** for `cancelled`; a scatter lists it under `refused`; `/a2a`
  and `/mcp` answer JSON-RPC **`-32003`** with `data.reason`; the LLM doors as `rpc/call`, or the stream's error event; the SDKs raise `CalleeRefusedError`. The refusal is not signed, so a grant's use is not given back on it. A target that restarted while the
  call was on its way can refuse a late copy of a call that ran before the restart: repeat only what can be done twice.
- **`Busy`** — the target is full and did not run the call: the queue of each of its receivers for the kind was (256 calls each, unless
  set), or a bulk call met its handler limit at every server of its kind. The other negative: the call may be sent again and runs once; wait a moment
  first, and longer each time, as [`rpc_call_when_free`](../../src/agent/service_handle.rs) does. `rpc_call` does not send it again. At the gateway's doors it is **`busy`**: JSON-RPC **`-32029`**, HTTP
  **`503`**, `CalleeBusyError` in both SDKs (in Python from `rpc_call` alone); the evidence says that nothing ran, a grant's use is given back (under `[tls]`), and a minted call's term is revoked. The
  reliable emit answers `{"ack": "timeout"}`.
  - It is said only of a call that no receiver took: never of one that waits or has begun.
  - The refused calls are gathered for 5 ms and told in one frame for each caller. Of a flood past 16,384 waiting calls, or 16 callers in 5 ms for
    long, some are told late or not at all, and end as a timeout (`GET /stats` `busy_calls.untold`).
  - Under `[tls]` the target signs it (`call/busy`), and one that does not verify is ignored: a made-up one would have a call sent again that ran. It names
    the call's frame by its nonce, which the target takes once, so a member that knows the nonce cannot have the target say it of a call that runs. The caller
    believes it for 30 s after the call began (a caller whose machine sleeps meanwhile counts them too slowly), from the process it sent the call to; what
    the target's next process says of it reads as `CalleeRestarted`, and where no process was known it is not believed. The target remembers a nonce for 60 s at the least, whatever floods it. A member that knows the nonce
    and is faster than the call can keep it from running, as a relay can by dropping it; it never runs twice by that. In plaintext a member on the call's path can make one up, as it can any reply.
  - The word to a caller the target has no link to goes by relays, as any answer does: to at most 16 callers in 5 ms.
  - Not covered: a kind the target does not serve, or suppresses, is answered by nobody, as before. A copy of a refused call that a relay holds for longer than the
    target remembers it (20 minutes at the defaults, one when that memory is full) would still run.
- **`Timeout`** is unchanged: the request was handed on, so it may have run — **unknown**, never a negative.
- **`CalleeRestarted`** — the target restarted while the call was under way, and its new process did not run it. The one the call was for may have:
  **unknown**, as a timeout, only known sooner. `504 callee_restarted` at the gateway, `CalleeRestartedError` in both SDKs (a timeout to a handler
  that catches one), `Unknown` in the evidence. **The library does not send the call again**; do so only if it may run twice.
- **How the node knows** ([`Names`](../../mycelium-core/src/process.rs)): each process draws a name at its start. A call that goes straight to its
  target is one copy and names nobody, so it reaches a target that has just restarted. One to a target outside the forwarding set to which no link stands may yet have to leave by relays, so it
  is named from the start, and one that has just restarted refuses it (`CalleeRestarted`). One that leaves by relays is in many copies, and carries
  the name of the process it is for; another process refuses it. A caller that has no link to the target and knows no name asks for it first, for a second at most and
  half the call's time; without an answer the call goes straight or not at all. Gate: `src/process_name_tests.rs`; the limits are on
  [what-is-proven](../operations/what-is-proven.md#a-call-runs-in-the-process-it-names).
- **Counted** on `GET /stats` as `rpc_requests`: `direct` (handed to the target's writer), `room_waits` (of those,
  after waiting for room), `via_shard` and `via_shard_unconnected` (no connected writer; the second, a writer without
  a socket), `not_sent`. Calls made *to* this node that do not show their sender are in `calls_refused_by_caller`
  ([whose call it is](../guide/09-security.md#whose-call-it-is); gate: `src/own_connection_tests.rs`).
- **To a target that restarted, or that this node does not know yet,** a request or a reply goes out all the same: on a new
  connection when the old one has closed, or once a route appears: within 10 s for a reply, while the caller waits for a
  request ([signal mesh](signal-mesh.md)).
- **Not built:** a request on the **shard fallback** (no connected writer: relays, a first contact, a writer without a
  socket) can still be dropped at the shard's hand-off to a full writer, and is then a `Timeout`; so can
  **`bulk_call`'s ticket**, which is sent by `emit_signal`, and a provider's **reply** on a full queue of the provider's own.
  A request handed on and then lost — in a batch written as its peer's process ended, in a failed dial, by a relay, or by the
  target's intake — is a `Timeout` too; it is not sent again, since it may have run ([gateway's own
  flood](../design/gateway-own-flood.md), Q2). What a node drops itself is counted in `individual_frames_dropped` on
  its `GET /stats`. The room
  wait does not watch a door's cancel: a call cancelled while its request waits for room is sent once room comes, and
  stopped by the cancel's forward.
- **Evidence:** `a_request_behind_a_full_writer_waits_for_room_and_is_served_once`,
  `a_request_whose_writer_stays_full_past_its_timeout_is_not_sent`,
  `a_request_to_a_writer_without_a_socket_goes_through_the_shard_counted` and
  `a_request_with_no_direct_writer_is_relayed_through_the_shard_counted`
  ([`src/request_room_tests.rs`](../../src/request_room_tests.rs)); at the gateway's door,
  `a_clients_call_behind_the_gateways_full_writer_waits_for_room_and_runs_once` and
  `a_clients_call_the_gateway_never_handed_on_is_answered_not_sent_and_never_runs`
  ([`src/agent/call_not_sent_tests.rs`](../../src/agent/call_not_sent_tests.rs)); the ledger's
  [`#rpc-request-not-dropped`](../operations/what-is-proven.md#rpc-request-not-dropped).

### Otherwise

- No guarantee or rule id of its own: a protected kind's call is decided by
  [`ae.preflight`](../reference/rule-catalogue.md#aepreflight) at a gateway and by
  [`provider.enforcement`](../reference/rule-catalogue.md#providerenforcement) at a provider that turns it on. A
  provider's refusal — authority not established, or `withdrawn` when its serve loop ends with a check still in flight
  (not a revocation) — is a reply body, not an `RpcError`.
- **Not built:** a typed refusal for a bulk fetch — a responder that refuses (over its cap, a certificate that does not
  verify, no roots for an `https` ticket, too old for one) sends nothing back, so the caller sees `Timeout`, which can
  be permanent, and the responder counts it (`bulk_fetches_refused`); an integrity check on a bulk payload beyond TLS; a
  plaintext ticket is fetched over plaintext, as the caller chose; the fetch goes to the caller's advertised address.
- **Evidence:** the [what-is-proven](../operations/what-is-proven.md) ledger has no row for service calls on their own;
  bulk under `gateway_tls` is the external review's row R7
  ([`plans/external-review-2026-10-31.md`](../plans/external-review-2026-10-31.md)).

## Go deeper

- **Guide:** [cookbook § The service layer](../guide/cookbook.md#reference--the-service-layer-rpc-bulk-scatter-gather-mailbox);
  [03, signals](../guide/03-signals.md) for the kinds.
- **Runbook:** [gateway TLS](../operations/gateway-tls.md) for `bulk_ca_pem_path`; [rbac](../operations/rbac.md) for the
  scopes.
- **Design:** [the gateway's own flood](../design/gateway-own-flood.md) (#864: why a request waits for room, and
  `not_sent`); otherwise the module docs are the record.
- **Code:** [`src/agent/rpc.rs`](../../src/agent/rpc.rs), [`src/agent/scatter.rs`](../../src/agent/scatter.rs),
  [`src/agent/bulk.rs`](../../src/agent/bulk.rs) and [`src/agent/service_handle.rs`](../../src/agent/service_handle.rs).
