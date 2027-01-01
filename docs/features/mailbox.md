# The mailbox

## What it is

A [mailbox](../guide/00-concepts.md#mailbox) delivers events to one node in order, through the gossip KV. Any node that
knows a target's id writes an event under `mailbox/{target}/{kind}/{hlc}/{sender}`; it spreads like any other key, so a target
that was down receives its pending events when it reconnects. The target's watcher hands events over in HLC order and
then deletes each one, gossiping the tombstone and queueing it to the WAL (not synced), so it is not delivered again
after a restart once the delete reaches disk — at-least-once: a crash before then can bring it back. Where the delete happens
differs by consumer: the in-process mailbox deletes an event when it enters the receiver's channel, the gateway's
stream only once it has handed the event to the HTTP connection.

The sender segment keeps two nodes' events apart when their clocks hand out one stamp (before ER1 the key held only
the stamp, and one of the two events was lost). The 2.40 shape, `mailbox/{target}/{kind}/{hlc}`, is still read. An
entry under a mailbox's prefix whose remainder is neither shape (a kind containing `/`, such as `a/b` under mailbox
`a`) is not that mailbox's: it is not delivered and not deleted. **Mixed fleets:** a target older than this release
delivers a salted event in order and with the right sender, but with `hlc_ts == 0`; upgrade receivers before or with
senders.

## When to use it, and when not

- **Use it when** a request or an event addressed to one node must not be lost because that node was briefly away,
  and must arrive in causal order.
- **Not when** many consumers should share work: that is the [tuple space](../guide/07-pipelines.md); and not when
  missing an event is fine, where a [signal](signal-mesh.md) is cheaper.

## Turn it on

This feature is turned on in code: every node has it, through [`service`](../../src/agent/mod.rs).

- [`deliver_event`](../../src/agent/service_handle.rs): write an event for a target and a kind; over HTTP,
  `POST /gateway/mailbox/deliver`.
- [`open_mailbox`](../../src/agent/service_handle.rs): receive this node's events of a kind, in HLC order; dropping the
  handle stops the watcher — at once, even while it waits for room in a full receiver: an event not yet handed over
  stays in the store for the next owner (ER38, R7-04; `a_dropped_handle_stops_a_watcher_blocked_on_a_full_channel`). Over HTTP, `GET /gateway/mailbox/{kind}` streams them.
- `mailbox_hlc_ordering`, in [`src/agent/mailbox.rs`](../../src/agent/mailbox.rs).

## See it work

[Hand a question to one node, and get the answer back](../examples/mailbox-llm.md) shows it as a moving diagram and walks
through the code of [`mailbox_llm`](../../examples/README.md#the-capability-matrix), which CI runs on every change. That a dropped gateway stream loses only what it had handed on is
`a_dropped_mailbox_stream_loses_only_what_it_handed_on`, in
[`src/agent/http/remainder_tests.rs`](../../src/agent/http/remainder_tests.rs).

## What it guarantees, and what it does not

- No guarantee or rule id: the mailbox registers nothing in the
  [guarantee catalogue](../reference/guarantee-catalogue.md) or the rule catalogue.
- **Not built:** an authenticated sender — the event's `sender` is written into the value by whoever delivered it and is
  not checked against the writer (the key's sender segment is the same claim), so a handler should not authorise on
  it; a durable delete — the delete of a consumed event is handed to the WAL's queue, not synced, so the mailbox is
  at-least-once: a consumed event can return after a crash before the delete reaches disk; exactly-once delivery — an in-process receiver dropped with events queued loses them, because the
  event was deleted when it entered the channel; events carry no expiry of their own, so an event for a node that never returns stays in every replica until it is
  deleted; delivery is to a node, not to an identity that moves; two in-process `open_mailbox` calls on one kind both
  deliver each event; a restarted target can redeliver an event before a peer's tombstone of it arrives (a window
  narrower since the delete reaches the WAL).
- **Evidence:** the [what-is-proven](../operations/what-is-proven.md#mailbox-sender-keyed) row for ER1 (two senders at
  one stamp, the foreign suffix, the delete after an abrupt exit); the row E fixes are in
  [post-360 hardening](../plans/post-360-hardening.md).

## Go deeper

- **Guide:** [send an event to the nodes it concerns](../develop/events-and-scopes.md), whose example delivers through a mailbox.
- **Runbook:** no runbook of its own; the gateway routes and their scopes (`mesh:read`, `mesh:write`, and a companion's
  family scope for its kinds — each checked only in a build with `compliance`, which the published node has; without it
  any valid bearer reaches the routes) are in [rbac § 2](../operations/rbac.md#2-scope-vocabulary-gateway-acls).
- **Design:** no design record; row E of the [post-360 plan](../plans/post-360-hardening.md) is the record of the
  gateway stream's delete-after-hand-off.
- **Code:** [`src/agent/mailbox.rs`](../../src/agent/mailbox.rs) and the mailbox routes in
  [`src/agent/http/mesh.rs`](../../src/agent/http/mesh.rs).
