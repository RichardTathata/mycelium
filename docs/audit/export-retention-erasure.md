---
theme: audit
---

# Keep, give away, delete

```mermaid
flowchart LR
  accTitle: Three things that happen to records and data
  accDescr: Each sealed record also goes to a store outside the fleet. Old records can then be removed from the fleet up to a signed checkpoint. Personal data is encrypted with a key for each person, and deleting the key makes every copy unreadable.
  L["the audit log"] -->|"each record"| S[("a store outside")]
  L -->|"up to a signed checkpoint"| P["pruned"]
  D["personal data,<br/>encrypted"] --- K["one key<br/>for each person"]
  K -->|"deleted"| X["no copy can be read<br/>any more, anywhere"]
```

## What it is

Two duties pull against each other. Records must be kept, often for years and where nobody in the fleet can touch them. A person's data
must go when the person asks, from every copy. This page says how to do both, and why they do not get in each other's way if you keep
them apart from the start.

## Why it matters

A volunteer leaves the Food-Rescue Co-op and asks that her address be deleted. It was in the shared state, so every node has it, and so
does every backup, and the node that is switched off in the cellar. Nobody can go round and wipe all of that. If her address was
encrypted under a key of her own, nobody has to.

## When to use it, and when not

- **Send records outside** as soon as the log is meant to prove something. Inside the fleet it is as safe as the fleet.
- **Encrypt by person** before you store the first address. Afterwards it is a migration.
- **Not** by deleting entries of the log. The gap is noticed, as it should be.

## How

### Send each record outside

Give the node a receiver before it starts. It gets each sealed record as it is, and cannot change one. In Rust it is an `AuditSink`,
handed over with `with_audit_sink`, and it has two methods:

| Method | What to do in it |
|---|---|
| `export` | store the record, `rec.encode()`, in order |
| `certificate` | **store this too.** It shows whose key signed the records. Without it, your archive proves nothing once the fleet is gone |

Do not wait for the network in them: put the record in a buffer and return. At most 4,096 records wait. After that the receiver misses some.
The log in the fleet still has them, and `audit_sink_unmirrored` on `/stats` counts them. Set an alarm on that number, and send the
missing ones again from the log. With [`[persistence]`](../reference/configuration.md#persistence), no number is given out twice, also
after a restart.

To check an archive later, build `AuditSigners::from_certificates` from the kept certificates and the CA's, and call `verify_linked`. That
checks signatures and links. An archive cannot tell what a thief signed with a stolen key. [An evidence file](the-audit-trail.md#give-it-to-somebody-who-has-no-node)
says more, since other nodes' notes are in it.

Choose a store in which nothing can be changed afterwards, and which people who run the fleet cannot reach.

### Keep the log in the fleet short

The log grows, and every node holds all logs. To remove the old part, a node first signs a checkpoint: up to here it was whole. Then the
rest can still be checked.

1. `agent.audit_checkpoint()?` signs a checkpoint at the newest record, and returns its number.
2. Look into your archive: every record up to that number must be there, without a gap. **Do not go by `audit_sink_unmirrored` alone.** Thousands
   of records can still be on their way, and if your receiver crashes, that is not counted.
3. Only then, `agent.audit_prune_to_checkpoint()` removes what lies before the checkpoint, and returns how many records that were. **This is for
   good.** What is not in the archive then is gone.

Do this from your program, once a day for example. **Each node does it for its own log,** and only up to a checkpoint that it made itself
and remembers. After a new key, or a restart without `[persistence]`, make a new one first. Otherwise nothing is removed, and the call
returns 0.

Never delete entries under `sys/audit/` by hand.

**The notes that other nodes made about your log are in their logs.** When those are pruned, the witnesses say the newest ones again.

The [evidence journal](decisions-and-evidence.md) is not part of this. It is a file on one node, and it only grows. Read it out with
`read_evidence_journal_from` from where you stopped last time. If you lose that place, you get the same records again, with the same
content. Plan the disk for it.

### Delete a person's data

Encrypt what is personal before you store it, with a key for each person:

<!-- snippet: examples/auditor_questions.rs#erase -->
```rust title="examples/auditor_questions.rs"
let sealed = registry.encrypt_for(subject, pii);
let _ = agent.kv().set("depot/volunteer/4471", sealed.clone());
note(format!("stored {} bytes of ciphertext at depot/volunteer/4471", sealed.len()));

let read_back = registry.decrypt_for(subject, &sealed).expect("readable while the key lives");
assert_eq!(read_back, pii);
note("readable — while the subject's key exists");

assert!(registry.destroy(subject), "the key existed and was destroyed");
note("→ destroy(subject)");

assert!(registry.decrypt_for(subject, &sealed).is_none(), "unreadable once the key is gone");
```

To delete, destroy the key. From then on no copy can be read: not in the shared state, not in the logs on disk, not in a backup, and not on
the node that was switched off. The bytes are still there, and say nothing.

**What you keep the keys in decides everything.** `SubjectKeyRegistry` holds them in memory, which is enough for a trial: after a restart
they are gone, and the data with them. For real use, keep the keys in a key service (KMS), and hand them over with `install_key`. To
delete, do both: delete the key in the service, **and call `destroy` in every program that was given it.** A running program has the key in memory and
goes on reading. The service must also delete the key from its own backups. A backup that holds the data **and** the key undoes the deletion.

### Know where the data must not go

Destroying the key does not help where the text stands in plain words:

- the details of an audit record, or a name in a [run's id](one-run-across-nodes.md);
- a log file, or a label of a metric;
- a wiki. `Wiki::erase_page`, called at the node of the curator, takes a page out of the store. If the store is a git repository, or is mirrored to one,
  the history keeps it. So erase the page first, then delete the mirror and every copy that it was pushed to, and then have it written anew with
  `GitMirror::rebuild()`. A wiki that lives in git itself is only for what may be public for ever
  ([the wiki](../operations/companions.md));
- an evidence file, or an archive, that somebody already has.

So write an id into the log, and keep the name behind it in the encrypted part. Then the two duties no longer meet: the log stays whole, and
the id leads nowhere.

### Keep data in one country

A fleet has no border inside it: what is shared reaches every node. So one fleet is one place. If data must stay in a country, run a fleet
there, and let others ask it through [a border between two fleets](../operate/federation-in-operation.md).

## Limitations

- **Limitation:** the key is wiped from memory as well as the program can. Copies can stay in places that it does not control. With a key
  service that matters less ([encryption at rest](../operations/crown-jewel.md)).
- **Limitation:** what was stored before you began to encrypt is not covered. Encrypt it now, or say in your notice that it is not
  ([who is responsible for what](../operations/shared-responsibility-matrix.md)).
- **Limitation:** nobody sends missed records again by itself, and the log of a node does not remove old records by itself
  ([the audit trail](../features/audit-trail.md)).
- **Limitation:** if you put back an older backup of a node, it can give out a number a second time. If your archive gets two records with
  one number, keep both, and [look for the cause](when-the-log-warns.md#two-histories).

## Examples that show this

- [The index](../../examples/README.md#the-capability-matrix): `auditor_questions` sends three records to a receiver, and deletes one
  person's data by destroying the key.

## Reference

- [The audit trail](../features/audit-trail.md), [the evidence journal](../features/evidence-journal.md).
- [Encryption at rest](../operations/crown-jewel.md): the disk itself. It is no replacement for a key for each person.
- [Who is responsible for what](../operations/shared-responsibility-matrix.md).
