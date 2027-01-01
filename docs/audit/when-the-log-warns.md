---
theme: audit
---

# When the audit log warns

```mermaid
flowchart TB
  accTitle: What a warning of the log can mean
  accDescr: A sign at the log leads to one of three causes. The node itself has lost something, somebody else has written or deleted, or the reader does not know a certificate. Compare with the copy outside the fleet before anything is repaired.
  S["a sign at the log"] --> Q{"compare with the copy<br/>outside the fleet"}
  Q --> A["the node lost something<br/>at a crash or a restore"]
  Q --> B["somebody changed<br/>or deleted records"]
  Q --> C["the reader does not know<br/>a certificate"]
```

## What it is

A log that notices changes is only useful if somebody knows what to do when it has noticed one. This page goes from the sign
to the cause, and says what to do first.

## Why it matters

One morning in Riverside the log of a depot has two histories. It could be a thief. It could also be that somebody put back
last week's backup. The two look alike for the first five minutes, and what you do in those minutes decides whether you can still
tell them apart.

## When to use it, and when not

- **Use it** when a reader, a number on `/stats` or the node's own log names the audit log.
- **Not** to set up the log, or to read it on a good day: [the audit trail](the-audit-trail.md).

## How

### First, keep everything

**Repair nothing yet.** Copy the node's `base_path`, the log as you read it, and
[the copy outside the fleet](export-retention-erasure.md#send-each-record-outside) for the same numbers. The node itself deletes
nothing that it cannot verify, and writes over nothing.

### What the check says

`GET /gateway/audit` has a `verify_error` for each log. It names the first number that does not fit. **Treat it as an incident,** unless it is one of the
two below that only say what this reader does not know, or you removed the old part of this log yourself.

| It says | It is | Do |
|---|---|---|
| `BadSignature`, `BrokenLink`, `SequenceGap`, `WrongOwner` | a record was changed, taken out, or put there by somebody else | an incident. Compare with the copy outside |
| `UnknownSigner` | this reader does not know the node's key yet | wait until the two have met, or look whether they have the same CA |
| `Unattested`, with `SignerUnknown` | the certificate is under a CA that this node does not know | ask a node that was there while that CA was in use, or check a file and give `--ca` twice |
| `Unattested`, with `NotSigned` | a record was changed or forged | an incident |
| `Unattested`, with another reason | a record does not stand, for example after its key was called stolen | an incident, until you know why. Read [what it rests on](the-audit-trail.md#ask-each-record-what-it-rests-on) |
| `Conflict` | there are two histories from that number on | [find the cause](#two-histories) |

After a new CA, a node that joins later cannot check what was signed under the old one. So before you drop an old CA, let every
node that must be able to check the history run for ten minutes more, with `[persistence]`, or make the evidence files then.

### When the end of a log is gone

Any member can delete records. What is then left still fits together, so look for these signs:

| Sign | Who shows it |
|---|---|
| `seen_beyond` on a log | a node that had seen more of it |
| `missing: true` on a note | the witness that had noted more of it |
| `verify_error` after the owner's next record | every reader |

Shortly after a start, `seen_beyond` can show for a moment, until the log has arrived. If it stays longer than a minute, treat it as
an incident.

### Another node saw something else

A note with `agrees: false` and `missing: false` says that this member saw **another** record under the same number. Either the log was replaced after that, or the
member does not tell the truth. It is an incident in both cases: compare with the other notes, and with the copy outside.

### Two histories

A reader does not choose between them. From that number on, every record is `conflict`.

| Cause | How to tell | So that it does not happen |
|---|---|---|
| two processes ran under one name | two machines or containers with the same certificate directory | one name, one process |
| an older backup was put back | the second history begins where the backup ends | give the node a new name after a restore |
| a restart without `[persistence]`, before the log had come back | the second history begins at a restart | `[persistence]` |
| somebody has the node's key | none of the above | [replace the key](../operations/cert-rotation.md) and call the old one stolen |

If you know the cause and it is harmless, the node can say so in its own log. Ask **each** reader that reports it for its
`conflict_points`, since they can have seen different ones, and give every point with the reason. `HASH` is its `content_hash`, all 64 characters:

```bash
mycelium audit branch --seq 4 --hash "$HASH" --reason "older backup put back on 27 December"
```

This needs the right `identity:write`. It hides nothing: the second history and your reason stay in the log for good, and the check
of an evidence file ends with 3 and not with 0.

### What the node says of itself

| On `/stats`, or in the node's log | It is | Do |
|---|---|---|
| `records signed with THIS NODE'S CURRENT KEY are in its log that it did not seal` | somebody has the key | replace it at once, and call the old one stolen |
| `audit_streams_in_conflict` above 0 | this node sees two histories of some log | as above |
| `audit_held_slots`, `audit_unverified_records` above 0 | in the node's own log there is something that is not its record, or a deleted one | an incident. Look at the place, and compare with the copy outside |
| `audit_linked_across_gap` above 0 | a record follows one that is no longer there | the same |
| `audit_streams_full` above 0 | a log is in more than eight pieces: records were deleted, or somebody with the node's key has planted some | look at that log. In the second case the node needs a new key |
| `governance_unaudited` rises | the log refused records | [`max_store_entries`](../reference/configuration.md#max_store_entries) is reached, or the details are too long |
| `audit_waiting_dropped` above 0 | the node started without `[persistence]` and had to record more than it can hold until its log had come | give it `[persistence]` |
| `audit_sink_unmirrored` rises | the copy outside did not get some records | [send those again](export-retention-erasure.md#send-each-record-outside) |
| `audit_head_journal_stalled` is true | the disk has not answered three times in a row | look at the disk. No restart is needed |
| `audit_head_journal_failed` is true | the disk refused | first copy `audit/head.journal` from the node's directory if you want to look at it: the node replaces it and keeps no copy. Then look at the disk. The node goes on by itself when the disk takes writes again, and names the records to send again. **Not if the volume was away:** then it stays so until the volume is back, and if that has another device number, until a restart |

### When the node does not start

| The message names | Do |
|---|---|
| `the audit head journal cannot be read` | keep a copy of the file. Put back a good one, or take it away and know that the node then begins from what its store holds |
| `the audit history journal cannot be read` | the same. Without the file, the node forgets what it saw, and older records can read `not_linked` |

[`mycelium doctor`](../features/doctor.md) says the first in the same words without starting the node.

**Restart nodes without `[persistence]` one at a time.** Their logs are only in the memory of the others. Go on to the next one when
`audit_waiting` on `/stats` is 0, and the restarted node again shows the logs of the others.

## Limitations

- **Limitation:** records that were deleted within minutes, before another node had looked, and whose owner was then kept from
  writing, show nowhere but in the copy outside ([the audit trail](../features/audit-trail.md)).
- **Limitation:** a witness can lie. If one disagrees, compare it with the others and with the copy outside before you believe either
  side ([what is proven](../operations/what-is-proven.md)).
- **Limitation:** a journal that was shortened in place while the node ran, as `logrotate` does with `copytruncate`, is not
  noticed. Never rotate these files under a running node ([the evidence journal](../features/evidence-journal.md)).

## Examples that show this

- [The index](../../examples/README.md#the-capability-matrix): `auditor_questions` changes a record and shows the error that follows.

## Reference

- [The audit trail](the-audit-trail.md), and [its feature page](../features/audit-trail.md).
- [Replace a key, and call one stolen](../operations/cert-rotation.md).
- [Diagnosing](../operate/diagnosing.md), for everything else.
