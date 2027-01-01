---
theme: audit
---

# Keep a log that shows when it was changed

```mermaid
flowchart LR
  accTitle: Who can speak for a node's log
  accDescr: A node seals each record with a link to the one before it. The log spreads to every node. Three other nodes note from time to time how far it goes. A copy of each record leaves the fleet. Somebody outside checks a file of the log with nothing but the certificate of the fleet's CA.
  N["a node<br/>seals a record"] --> L["its log,<br/>each record linked<br/>to the one before"]
  L --> W["three other nodes<br/>note how far it goes"]
  L --> S["a copy<br/>outside the fleet"]
  L --> F["an evidence file"]
  W --> F
  F --> A["checked by somebody<br/>with no node"]
```

## What it is

Every node can keep a log of who did what to what, and how it ended. The node signs each record, and each record names the
one before it by its hash. So a record that was changed, or taken out of the middle, shows at every reader. The log is part
of the shared state: every node holds every node's log, and there is no central one.

## Why it matters

In spring the Food-Rescue Co-op is asked who let van 7 out on a day when it should have stood still. There is a log, and it
names somebody. The next question is the harder one: how do you know that nobody has changed that line since? "We trust our
people" is an answer about people. This page gives one about the log.

## When to use it, and when not

- **Use it** where you will have to show later who changed or started something, to somebody who does not take your word.
- **Not** for the content of each call. The log says that a call was made and how it ended.
- **Not** as the record of each decision of a policy. That is [a file of its own on the node](decisions-and-evidence.md), and
  the log only points to it.

## How

### Turn it on

The log needs a build with `compliance`, as the ready-made program is, and a [`[tls]`](../reference/configuration.md#tls)
table, because the node signs with its identity. Two more settings decide how much it is worth:

| Setting | Without it |
|---|---|
| [`[persistence]`](../reference/configuration.md#persistence) | the node forgets at a restart what it saw and what it sealed. It asks the other nodes for its own log first, and waits up to ten seconds |
| [`max_store_entries`](../reference/configuration.md#max_store_entries) left at 0 | a full store refuses new records. The call that wanted to write one gets an error |

The gateway then writes its own records, for example when somebody changes a rule of the fleet through it. Your program adds
what it does:

<!-- snippet: examples/auditor_questions.rs#seal -->
```rust title="examples/auditor_questions.rs"
for (target, outcome) in [
    ("depot/van-3",  AuditOutcome::Success),
    ("depot/van-7",  AuditOutcome::Success),
    ("ledger/audit", AuditOutcome::Denied),
] {
    agent.audit(AuditAction::Invoke, PRINCIPAL, target, outcome, None)
        .expect("seal an audit record");
}
```

Keep the details short, and keep personal data out of them. The log goes to every node, and
[nothing takes a word out of it again](export-retention-erasure.md).

### Read it

```bash
curl -H "Authorization: Bearer $TOKEN" "http://127.0.0.1:8300/gateway/audit?node=10.0.0.7:8080&limit=100"
```

The token needs the right `audit:read`. Without `node` you get the logs of all nodes.

### Ask each record what it rests on

A signature says **which key** signed. It does not say **when**. Whoever has stolen a node's key can write a record with any
date. So the answer never says just "valid". It says whether a record stands, and on what:

| `is` | `basis` | What it rests on |
|---|---|---|
| `attested` | `current_key` | the node's key of today signed it |
| `attested` | `linked_by_current_key` | an earlier key signed it, and the key of today stands behind it |
| `attested` | `seen_here` | the node you ask saw it while its key was good |
| `attested` | `witnessed` | other nodes say that they saw it while its key was good |
| `attested` | `own_word` | its key has been called stolen since, and only the node itself vouches for it. If the thief had the node too, this is worth nothing |
| `unattested` | `not_signed` | changed, or forged |
| `unattested` | `signer_unknown` | signed, but under a CA that this node does not know. Often an earlier CA of the fleet, so this is no proof of a forgery |
| `unattested` | `not_linked`, `after_key_ended`, `key_stolen` | signed by an earlier key, and nothing shows that it was there while that key was good |
| `conflict` | `two_branches` | the node has two histories from here on |

**When you cite a record, cite its basis too,** and its `content_hash`. The hash changes if anything in the record does.

### Let other nodes vouch

What one node saw helps nobody outside. So nodes note each other's logs: how far the log went, with which hash, and when. Three
nodes do this for each log, and nobody has to choose them. They do it every six hours
([`audit_witness_secs`](../reference/configuration.md)).

**Those six hours are the gap.** If a node's key is stolen, nobody but the node itself can vouch for what came after the last
note. Before planned work, ask for one now. The command reads its token from `MYCELIUM_GATEWAY_TOKEN`, needs the right
`audit:write`, and exits with 1 if no node answered:

```bash
mycelium audit note --gateway http://127.0.0.1:8300
```

Two nodes give each log one witness, and a node alone has none. A note is the word of a member, and not more: read who the
witnesses are before you rest a case on them. In a small fleet, send [a copy outside](export-retention-erasure.md#send-each-record-outside)
as well.

### Give it to somebody who has no node

```bash
mycelium audit evidence --node 10.0.0.7:8080 --out van-7.evidence --gateway http://127.0.0.1:8300
mycelium audit verify van-7.evidence --ca ca-cert.pem
```

The first command needs the right `audit:read`. It writes the log, the certificates and the notes into one file. The second checks it anywhere, with no node
and no network. The reader needs the certificate of the fleet's CA, and **has to get it from you by another way than the file**.

| It exits with | Meaning |
|---|---|
| 0 | every record stands and follows the one before it. Read in the report on what basis: `own_word` ends with 0 too |
| 3 | the same, and the node has explained a second history. Read why |
| 1 | something does not stand, or is missing, or a witness saw something else |
| 2 | the file cannot be read, or no CA certificate was given |

**The file holds the whole log:** names, addresses and details, also those of the witnesses. Nothing can be taken out of it
unnoticed. Whoever must not see all of that must not get the file.

Somebody who makes such a file can leave out the end of the log, or a note that disagrees. So a careful reader asks a second
node for the same file, and compares the last number and its hash.

### When something does not fit

[When the log warns](when-the-log-warns.md) has a table for each sign, and says what to do about two histories.

## Limitations

- **Limitation:** the log shows that a record was not changed. It does not show that everything was recorded
  ([the audit trail](../features/audit-trail.md)).
- **Limitation:** any member can delete the newest records of any log. The next record of the owner shows it. If the owner is kept
  from writing one, and no other node had looked, nothing does
  ([what shows it](when-the-log-warns.md#when-the-end-of-a-log-is-gone)).
- **Limitation:** if writing the record fails, the action is not refused. It is counted, and the node says so in its own log
  ([the audit trail](../features/audit-trail.md)).
- **Limitation:** if the key of the fleet's CA is stolen, no file proves anything any more. Keep that key on no node
  ([certificates](../operations/cert-rotation.md)).

## Examples that show this

- [The index](../../examples/README.md#the-capability-matrix): `auditor_questions` seals three records, changes one as somebody
  with access to the store could, and shows that the check then fails.

## Reference

- [The audit trail](../features/audit-trail.md): what is turned on where, and what CI tests.
- [`audit.chain` and `audit.sink`](../reference/guarantee-catalogue.md#audit.chain), as a node reports them.
- [The command line's JSON](../reference/cli-json.md), for a program that reads the report.
