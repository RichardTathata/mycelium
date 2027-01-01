---
theme: secure
---

# Know which shared records you can rely on

```mermaid
flowchart LR
  accTitle: A record counts for its signature, and not for its place
  accDescr: Any member can write to any place in the shared state. A reader that decides something looks who signed the record, whether it belongs to this place, and whether it is the newest. If one of these is not so, the record counts as not there, and that is counted.
  M["any member"] -->|"can write anything<br/>anywhere"| S[("shared state")]
  S --> R{"signed by the right one?<br/>for this place?<br/>the newest?"}
  R -->|"yes"| U["it counts"]
  R -->|"no"| X["as if it were not there,<br/>and counted"]
```

## What it is

All members share one state, and **any member can write, change or delete any entry in it.** That is so on purpose: no node has to ask another one. For a
temperature it does not matter much. For a record that says who may do something, it would. Such records carry a signature, and the reader checks it each time. Where an
entry stands proves nothing.

## Why it matters

In the shared state of Riverside there is an entry: "the workshop may open the cold store". It stands exactly where such entries belong. The workshop did not ask for it, and the
office never wrote it. If the cold store only looked at the place, the door would be open.

## When to use it, and when not

- **Use it** to judge what a member that has gone bad could do.
- **Use it** when your own program decides something by an entry that others can write.
- **Not** to keep strangers out. That is for [certificates](../operations/cert-rotation.md): this page is about those who are in.

## How

### What the library checks by itself

In a fleet with certificates, each of these is signed, and read only if the signature is right. **Without `[tls]` there is none of this,** but for the lines of the catalogue: who published something is checked in every fleet.

| Record | Who has to have signed it |
|---|---|
| a node's keys | the certificate that the fleet's CA gave to this node |
| a node's role | the node, with the key of its certificate |
| the removal of a member | a key in [`membership_authorities`](../reference/configuration.md) on the reading node |
| who may provide a capability | a key in [`capability_authorities`](../reference/configuration.md) on the reading node |
| a right, and the list of rights taken back | the issuer that the guarding node names |
| a component that may be installed | a key in the host's [`trusted_publishers`](installing-code-safely.md) |
| the audit log of a node | the node itself |

Statements in the knowledge layer can be signed too. There **you have to ask for it:** a reader also counts statements that nobody checked, until you set `UncheckedRule::Exclude`
([work with what others say](../develop/meaning-and-knowledge.md)).

Note the last words in several lines: **the list of whom to believe is in the file of the node that reads.** A record can never say of itself whom you should trust.

### What it does not check

These carry no signature that is checked when they are read, and any member can write them. With some, little can go wrong:

- offers: a member can offer any service, unless a policy says who may ([next section](#say-who-may-provide-a-service));
- marks such as "I am busy", wishes for the size of a group, and suggested settings.

**With these, more can go wrong:**

| Record | What a member could do with it | What helps |
|---|---|---|
| the result of a vote: who has the lock, who leads, which value was decided | claim a lock that it does not have | the place that the lock protects checks the number that comes with it ([agreement](../develop/agreeing.md)) |
| the text of a prompt skill | change what the skill does, at every node | compare the text with your own copy, and keep nothing in it that decides who may do what |
| who is in a group, and the exception to where voters must stand | add itself, or lift the rule | [a fixed list of voters](../develop/agreeing.md#fix-who-may-vote) |
| the saved state of a LangGraph or Strands agent | change what the agent remembers | let only members in whom you trust, and check what matters again |
| the sender of an event in a mailbox, the author of an entry in a log | write another's name | decide nothing by that name |
| entries that your program writes with `set` | anything | sign them, if something depends on it ([below](#do-the-same-in-your-own-program)) |

### Say who may provide a service

Without more, any member can say "I am the cold store". To prevent that for a service, an authority of yours signs which role a provider needs:

```bash
mycelium authority capability-policy --authority authority/ --capability store/open --role cold-store \
  --reason "agreed on 3 May" --out store.txt
mycelium authority carry store.txt --gateway http://127.0.0.1:8300
```

Every node must list the authority's public key in `capability_authorities`. Then each of them passes over providers without the role. Nodes that list no authority ignore such policies, all of
them. `cap.provider_policy` in the [report of a node](../audit/what-a-node-enforces.md) tells you which of the two it is.

**Keep the directory `authority/` on no node.** It is a key like that of the CA.

### Do the same in your own program

If an entry decides something, follow these four steps. The library does the same.

1. The one who is responsible signs it, over the content **and** the place where it belongs, and with a number that goes up.
2. The reader has the public key in its configuration, and not from the shared state.
3. The reader checks the signature, the place and the number each time. If anything is wrong, it acts as if the entry were not there.
4. **"Not there" must be the safe answer.** If a missing entry opens the door, whoever can delete opens it.

`agent.sign_app("seed-orders", bytes)` signs with the node's identity under a name of your own, so that the signature is good for nothing
else. `sig::verify_app` checks it, and wants the id of your fleet, from `agent.fleet_id()`. Ask `agent.trusted_identity_keys(node)` for the keys at each check, and do not keep them: a key can be taken back.

### See that somebody tries

| On `/stats` | It rises when |
|---|---|
| `sys_namespace_violations` | another member has written to a record that belongs to this node |
| `cap_authz_unsigned_policies` | there is a policy for a service that no listed authority has signed. Nobody can provide that service until a signed one comes |
| `kv_future_stamps` | an entry has a date far in the future, which would win against every later one |

All three should be 0. They **tell** you of it, and do not prevent it. So set an alarm on them, and look for the member behind it.

## Limitations

- **Limitation:** a member can delete or flood what it cannot forge. Then a service can be missing for a time. Against that helps only to
  [remove the member](../operations/cert-rotation.md) ([threat model](../threat-model.md)).
- **Limitation:** an entry dated far ahead is counted and still holds its place. Writing it again does not help until that time has come
  ([what is proven](../operations/what-is-proven.md#far-future-stamp-holds-its-key)).
- **Limitation:** a node says its own role. That it is signed shows that the node said so, and not that anybody agreed
  ([roles](../operations/rbac.md)).
- **Limitation:** several members that work together against the rest are beyond this. Fix [who may vote](../develop/agreeing.md#fix-who-may-vote), and keep the list of members
  small ([threat model](../threat-model.md)).

## Examples that show this

- [A curator hands over](../examples/curator-handover.md): an appointment that stands in the store, and a former curator whose write is refused.
- [Who repairs what](../examples/repair-manuals.md): a cheaper offer that nobody signed, and a host that passes it over.

## Reference

- [Node identity](../features/node-identity.md), [how things are signed](../features/signing-envelope.md),
  [the shared state](../features/gossip-kv.md).
- [Every prefix of the shared state, and who owns it](../../src/lib.rs).
- [The threat model](../threat-model.md).
