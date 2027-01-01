---
theme: develop
---

# Errors, tests and habits that help

```mermaid
flowchart LR
  accTitle: Three endings of every operation
  accDescr: An operation ends in one of three ways. It was done. It was not done, and you may try again. Or nobody knows, and you may only try again if a repeat does no harm.
  OP["you ask for something"] --> Y["done"]
  OP --> N["not done:<br/>mend it or try again"]
  OP --> U["unknown:<br/>repeat only if it does no harm"]
```

## What it is

This page is for the day after your first fleet runs: what errors mean, how to test a program with several nodes, and the mistakes
that we and others made.

## Why it matters

The kitchen in Riverside ordered 40 loaves twice. The first order had ended with a timeout, and the program took that for a no. In a
fleet, "no answer" is an ordinary ending, and the code that handles it is the code that decides whether there are 40 loaves or 80.

## When to use it, and when not

- **Read the errors** before you write the first retry.
- **Read the part on tests** before you write the first test with two nodes.
- **For what to write into your own project** about Mycelium, such as the dependency and the names you may use, see
  [the contract for integrators](../guide/building-on-mycelium.md).

## How

### Read an error

| Error | From | Was it done? | What to do |
|---|---|---|---|
| `GossipError` | making or starting a node | no | read the field it names, and mend the configuration. [Why a start is refused](../features/doctor.md#why-a-start-is-refused) |
| `RpcError::NotSent` | a call | no | try again |
| `RpcError::Timeout` | a call | **unknown** | try again only if a repeat does no harm |
| `RpcError::CalleeRestarted` | a call | **unknown**: the process that is gone may have done it | the same |
| `RpcError::ContextTooLarge` | a call | no | send less with it |
| `BulkError::Timeout` | a large call | **unknown** | look at the provider first: it may refuse for good, and it logs why |
| `BulkError::CalleeRestarted` | a large call | **unknown** | try again only if a repeat does no harm |
| `BulkError::NoHttpPort`, `PayloadTooLarge` | a large call | no | give the node an `http_port`, or send less |
| `ScatterError` | asking many | some answered; for the others it is **unknown** | ask for fewer answers. Asking again can do the work twice |
| `ShardError::NoProviders` | sending by key | no | wait for a provider |
| `ShardError::Refused` | sending by key | no | a rule said no: read the reason |
| `ConsistencyError::Superseded` | an agreement on a value | another value was decided | read it |
| `ConsistencyError::Timeout` | an agreement | **unknown** | read, then try again |
| other `ConsistencyError` | an agreement | no | [each refusal, and what to do](../features/consensus-electorates.md#refused-electorate_unavailable) |
| `ReceiptError::DeliveryUnknown` | a write with a receipt | **unknown** | repeat it with `retry_with_receipt`, not as a new write |
| `ReceiptError::Conflict` | a write with a receipt | no | the same id was used for two things: a mistake in your program |
| `ReceiptError::DurabilityNotEstablished` | a write that must be on disk | not here, and not sent on. **But it may appear after a restart,** if the disk failed or answered late | mend the disk, then write again |
| `ReceiptError::Rejected`, `StoreFull` | a write with a receipt | no | read the reason; make room |
| `SchemaError` | publishing a schema | no | mend the file |

A refusal by the other side is not an error of the call. It is an answer that says no; read it.

Most of these types can get new members later. End your `match` with a branch for the unknown, and treat it as "you do not have it"
for a lock, and as "unknown" for anything that has an effect.

### Test with several nodes

- **Wait for what you need, not for a time.** Look again and again until the peers are there, or the offer is visible, with a limit.
  A fixed pause passes on your machine and fails on a slow one.
- **Wait for two things before the first call:** the provider is visible, **and** both nodes have a peer. The offer can arrive before
  the connection that the call needs.
- **With certificates, wait for a third:** each node must have learned the other's identity, or the first messages are dropped and
  come later.
- **Give each node its own port,** and take ports below the range that your system gives out by itself. Two nodes that ask for "any
  port" one after the other can get the same one.

The co-op's examples do all four ([`provisioning`](../../examples/coop/src/bin/provisioning.rs)).

### Habits that help

| Do | Because |
|---|---|
| keep the handles that `advertise_capability`, `declare_requirement` and others return | when they are dropped, the offer or the need is gone at once |
| let a node report its own load | a load that others write is out of date and wrong ([opacity](events-and-scopes.md#leave-a-busy-node-alone)) |
| look at the mark before you send work | `resolve` also returns busy providers |
| offer a capability `tool/<name>` next to a tool that somebody may need | a need looks at offers, and a tool alone is not an offer |
| end a prefix with a slash when you scan | without it the whole store is read |
| put the keys of your program under one name of its own | the library and others use the same store |
| ask one more node when one says that all is well | each sees only what it sees ([diagnosing](../operate/diagnosing.md#read-the-caveat-first)) |

### Choose who should hear it

You rarely want the whole fleet. Make a group when only some should act on a signal, when only some should decide, or when there
should be one leader for one part. `join_group("drivers")` is for a list that you keep.
[A group by what nodes offer](a-fleet-that-grows.md#keep-a-group-at-a-size) keeps itself.

### Find the right page

| How do I … | Page |
|---|---|
| start a node in my program? | [Get and start a node](../operate/get-and-start-a-node.md) |
| keep a value on disk for certain? | [What an answer proves](../guide/18-contracts-and-receipts.md) |
| do something outside exactly once? | [A destination that recognises repeats](../features/destination-commit.md) |
| play a rare failure again? | [Replay](../features/replay.md) |
| decide which tools an agent may use? | [Authorising actions](../guide/20-authorising-actions.md) |
| stop the work of somebody who was replaced? | [Mandates](../guide/21-mandates.md) |
| keep a text that a group maintains? | [The wiki](../features/wiki-substrate.md) |
| bring a component into the fleet? | [Capability lifecycle](../operate/capability-lifecycle.md) |
| show other organisations what we offer? | [AgentFacts](../features/agentfacts.md) |

## Limitations

- **Limitation:** no error can tell you that nothing happened when the other side did not answer. The library says "unknown" instead
  ([a timeout is not a no](../features/service-calls.md#a-request-the-node-could-not-send)).
- **Limitation:** a provider that refuses to fetch a large payload does not tell the caller. Only its own log and counters say why
  ([service calls](../features/service-calls.md#otherwise)).

## Examples that show this

- [The co-op's examples](../../examples/coop/README.md): a dozen small programs with several nodes each, all with the waiting rules
  from above.
- [The index](../../examples/README.md): every example, by what it shows.

## Reference

- [The contract for integrators](../guide/building-on-mycelium.md): the dependency, the public calls, and the reserved names.
- [Patterns and pitfalls](../guide/14-patterns-and-pitfalls.md), with the story behind each.
- [Words and what they mean](../guide/00-concepts.md).
