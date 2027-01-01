# Mycelium — Audit & Evidence Operations Runbook

Operator-facing guide to the WS2 tamper-evident audit trail (`compliance`
feature). Concept and API: [`docs/guide/09-security.md`](../guide/09-security.md)
§The audit trail in practice. Architecture invariants: `CLAUDE.md` §Audit trail.

Like RBAC, audit signing requires the TLS identity — `compliance = ["gateway",
"tls"]`. A node with no `GossipConfig::tls` cannot seal signed records; under
`compliance` `agent.audit()` returns `InvalidField` and the event is logged, not
written. Configure TLS on every node that must produce evidence. **A node that
attaches an audit sink without `[tls]` refuses to start** (since 2.20.0,
`an_audit_sink_without_tls_refuses_the_start`): records are sealed with the node
identity, so the sink would receive nothing — `start()` returns `InvalidField`
naming `with_audit_sink` and `[tls]`. Configure `[tls]` or remove the sink.

---

## 1. What gets recorded, and where

| Build | Trail key | Signed | Hash-chained |
|---|---|:-:|:-:|
| default (no `compliance`) | `audit/{ts_unix_nanos}/{node}` | ✗ | ✗ |
| `compliance` | `sys/audit/{node}/{seq:016x}` | ✓ | ✓ |

Each `compliance` record carries: the recording `node_id`, a per-node monotonic
`seq` (genesis = 0), an `hlc` timestamp, the `principal` (who caused the event),
an `action` (`Write`/`Read`/`Invoke`/`Admin`), the `target` resource, an
`outcome` (`Success`/`Denied`/`Error`), optional `detail`, and `prev_hash` (the
SHA-256 content hash of the previous record in this node's stream).

**The chain is per-node.** There is no global chain (that would need a
coordinator). Verify each node's stream independently; the cluster trail is the
union of those streams.

**The head survives a restart with `[persistence]`.** At `start()` — after the identity is
loaded and persisted state replayed, before anything can seal — the node folds its own
persisted stream, verified from genesis (or the newest signed checkpoint, §5) under its
retained keys, and resumes sealing after the last record that verifies (`audit::restore_chain_head`).
**Nothing existing is ever sealed over** (post-360 plan row Q): a record that does not verify is kept
untouched and reported — an `error` log naming the node and the seq range, `GET /stats`
`audit_unverified_records` (a count) and `audit_unverified_from_seq`, the guarantee report's
`audit_unverified` — and a seal skips any slot such a record occupies, linking across it by hash (only
the contiguous run of occupied slots after the head is passed; a far-away record is never followed;
the sequence never wraps). Only `{seq:016x}` keys whose record names that seq are read as records;
anything else under the stream is counted (`audit_malformed_keys`) and ignored. **A slot is never sealed
at twice** (its [upgrade note](../guide/deprecations.md#245-a-slot-of-the-audit-stream-that-holds-anything-but-this-nodes-record-is-never-sealed-at-auditsink-rev-3-promises-one-record-per-seq-2450-995)): a slot that holds anything other than a
record of this node — a planted value, bytes that do not decode, a record naming another seq or node — or a
tombstone is **held**. The node may have signed a record there and offered it to the sink (a seal a planted value
superseded is still mirrored), so no seal takes it: recovery moves the head past the held slots directly after it,
and a seal steps over one exactly as over an unverified record. Recovery counts every held slot in the stream,
below the head too, on `GET /stats` `audit_held_slots`, and names them in an `error` log at `start()`. **The head
journal** (`[persistence]` with a sink attached): before the drain offers a record to the sink it
appends the record's `seq` and hash to `{base_path}/{node}/audit/head.journal`, fsynced, and recovery resumes past the
highest `seq` the journal holds and links to that record — so a record the node offered is never signed again at its
`seq` whatever the store kept: a write lost at a crash, a record deleted and its tombstone swept, a pruned stream
whose checkpoint was removed. A journal that does not read refuses the start, naming it. The record after a
superseded seal links to the superseded record, which the store does not hold; the node's own stream reads it as
**linked across a gap** — signed by the node, every slot between it and the previous record held, or empty at or below
the head journal's highest seq (a record the store lost at a crash) — not as unverified
(`AuditSegments::linked_across_gap`; `GET /gateway/audit` `segments.linked_across_gap` and `linked_across_gap_seqs`),
and `audit_verify` names the gap it crosses. **Such a record skips the hash-link check by design**, so a non-zero
`linked_across_gap` means genuine records whose predecessor was lost or overwritten: alert on it, not only on
`unverified`. A record from an earlier branch of the node's own chain can read as linked this way only outside the
promise — a node without `[persistence]`, or one restored from an older backup. A stream reads
**segment by segment** (`GossipAgent::audit_segments`, `GET /gateway/audit` `segments`): the verified
prefix and the tail linked to it verify; the planted records do not. `audit_prune_to_checkpoint`
prunes only records that verify. Without persistence there
is nothing to recover from and the stream restarts at seq 0 (peers' copies are not consulted). A
stream whose first present record has no anchor — seq 0 deleted by hand with no checkpoint at the
first record — is reported the same way (`audit_verify` names the `SequenceGap`). **A node upgraded
after a rotation on a version before row Q** reports its pre-upgrade records as unverified until its
history is re-anchored; nothing is destroyed. **Rotate-and-revoke before a restart**
([cert-rotation.md](cert-rotation.md) § Compromise remediation): the rotation seals a record that puts the history under the new key, so
the stream still reads after the restart, what the stolen key signed as the node's own word ([§3](#3-verifying-evidence)). The node takes up nothing a stolen key
signed after the stated time, nor, with `[persistence]`, beyond the last record it had seen of itself: whoever has the key could have written it.

---

## 2. Querying the trail

```bash
# All streams, verified, most-recent 100 records each:
curl -H 'Authorization: Bearer <audit-token>' \
     'http://NODE:PORT/gateway/audit?limit=100'

# One node's full stream:
curl -H 'Authorization: Bearer <audit-token>' \
     'http://NODE:PORT/gateway/audit?node=10.0.0.7:8080'
```

The endpoint requires the `audit:read` scope (configure a `gateway_scoped_tokens`
entry granting it — see [`rbac.md`](rbac.md) §2). Response shape:

```json
{ "streams": [
  { "node": "10.0.0.7:8080",
    "count": 1422,
    "standing": { "attested:current_key": 1400, "attested:linked_by_current_key": 22 },
    "conflict_from_seq": null, "conflict_points": [], "explained_branches": [], "seen_beyond": null,
    "verify_error": null,
    "segments": { "signed_and_linked": 1422, "unverified": 0, "linked_across_gap": 0, … },
    "head_hash": "9f86d081…",
    "records": [ { "seq": 1421, "hlc": 173…, "principal": "10.0.0.3:8080",
                   "action": "Invoke", "target": "orders/place",
                   "outcome": "Success", "detail": "…", "content_hash": "…",
                   "standing": { "is": "attested", "basis": "current_key", "key": "current",
                                 "why": "signed by the node's current key", "seen_at_ms": null } } ] } ] }
```

`standing` of a stream counts its records by standing and basis; `standing` of a record is its own ([§3](#3-verifying-evidence)).
`segments` counts signatures and links alone: a record a thief signed with the node's key is `signed_and_linked` too.

Programmatically: `agent.audit_history(&node)` (each record with its standing), `agent.audit_stream(&node)` (the records alone, not
judged), `agent.audit_verify(&node)` (the whole stream: how many records stand on each basis, or the first reason one does not),
`agent.audit_stream_nodes()`. `agent.audit()` of both SDKs reads the route above, and
`audit_stands` / `auditStands` says whether a record counts.

---

## 3. Verifying evidence

**A signature shows which key signed a record. It does not show when.** Whoever holds a key of a node, a thief too, can write a record
with any date in it. So there is no plain *verified* here. Each record has a **standing**, and the standing has a **basis**:

| `is` | `basis` | What it rests on |
|---|---|---|
| `attested` | `current_key` | the node's current key signed it |
| `attested` | `linked_by_current_key` | an older key signed it, and a record or checkpoint under the current key is linked on top of it. The node itself stands by it |
| `attested` | `seen_here` | this node saw it in the stream while its key was good, at `seen_at_ms` by this node's clock |
| `attested` | `witnessed` | its key is not current or was called stolen since, and `witnesses` other nodes say that they saw it while the key was good, the first of them at `seen_at_ms` by its own clock ([notes](#notes-by-other-nodes)). It is their word |
| `attested` | `own_word` | its key has been called stolen since, and only the node's newer key vouches for it. **Worth nothing if the thief had the node and not only its key** |
| `unattested` | `not_signed` | no key certified for the node signed it: edited, or forged |
| `unattested` | `signer_unknown` | it is signed, and this node cannot check by whom: the certificate of the key is under a CA this node does not trust. **Neither a forgery nor an unsigned record**; an earlier CA of the fleet is the likely one ([after a new CA](#after-the-fleets-ca-was-replaced)) |
| `unattested` | `not_linked` | an older key of the node signed it, and nothing shows that it did so while the key was good |
| `unattested` | `after_key_ended` | it is dated after its key was retired, or after the time from which it was called stolen |
| `unattested` | `key_stolen` | its key was stolen, and nothing shows that the record was there before |
| `conflict` | `two_branches` | from this record on, two branches of the stream both have support |

`key` says what is known of the key: `current`, `past` (replaced), `retired`, `stolen`. **Cite the basis with the record**, in a report as on
a screen: `own_word` is not `seen_here`.

**What a node remembers.** Every ten minutes, after each checkpoint and when it stops, a node looks at every stream it holds, and keeps
three things: a few points of each chain, with the time it saw them; the certificate of each key that signed a record it holds; and the
checkpoints it made itself. With `[persistence]` they are in `{base_path}/{node}/audit/history.journal`; without it they end with the
process, and a node that comes back judges by the current keys alone. A point seen less than five minutes before a stated theft does not
count, since clocks differ. A look checks the signature of each record once, and again only where the record, its signature or the node's keys changed; it keeps 32 bytes in memory for each record. So a node knows the streams it holds up to ten minutes back. What another reader can be shown is less: the [notes](#notes-by-other-nodes).

### Notes by other nodes

What a node saw it keeps for itself, and somebody outside the fleet has to be told. So **other nodes note each stream in their own audit log**: a record with the target
`audit/witness` that says which stream they saw, up to which seq, with which hash, and when. Nothing more: a note is no opinion on what the records say.

- **Who.** Nobody appoints witnesses, and there is nothing to set. For each stream every member has a rank, from a hash of both names, and the first three note it. Where
  one is down, or is built without `compliance`, the next one steps in, a quarter of the interval later.
- **How often.** Every six hours (`audit_witness_secs`), where the stream has something new. **That is the stretch of a node's log that nobody but the node can vouch for
  after its key is stolen.** With one hour instead it is one hour, and in a fleet of 100 nodes the notes take about 1.7 MB a day on every node instead of about 0.3 MB.
- **A small fleet has fewer.** Three nodes: each stream has two witnesses. Two nodes: one. A node alone has none, and after a theft its log is its own word. With one or two witnesses,
  whoever takes one more node can take the witness: send the log to a [sink](#4-export-to-an-external-siem--worm-soc-2-ws-c) outside the fleet as well.
- **What a witness is worth.** It is a member's word, and a member can choose its name, and with it to be a witness of a stream. **Without the node's key, three witnesses of one hand can only say nothing, or
  that they saw something else:** a record the node did not sign stands on nobody's word. **With a key stolen from the node, one lying witness is enough** to make a forged record read `witnessed`. So the answer says how many
  there are, and `notes` in `GET /gateway/audit` says who: look at them before you rest a case on the word. One that saw *another* record at a seq is shown with `agrees: false`. That alone makes no conflict, or any member
  could make every stream one.
- **Their clocks.** The time in a note is by the witness's hybrid clock, which every message from another node pushes on, so a witness whose own clock is behind does not vouch for what was written after a theft. One dated more than
  five minutes ahead of the reader counts when its time has come, and one from before the record's own date counts for nothing. A witness that was away notes what it finds when it is back, with that time.
- **What they cost.** A note is one record and one signature, about 0.7 KB for three streams, on every node like any audit record. For six hours in which every node's log grew, where what a node
  notes falls due together, as it soon does (up to three times as many records until then):

  | Nodes | Notes | Bytes on each node | Signatures made by a node | Signatures each node checks |
  |---|---|---|---|---|
  | 100 | 100 | 70 KB | 1 | 100 |
  | 1,000 | 1,000 | 0.7 MB | 1 | 1,000 |

- **How old ones go.** They are records of the witness's log, and go when the witness [prunes](#5-retention--checkpoint-export-prune-soc-2-ws-d) it. It then says them again in one or a few new records, at most sixteen for each stream and
  further apart the older they are, as it does after a rotation of its own key, for the records that are still held. **A node that never prunes keeps every note.**
- **When a witness writes none.** While its own log does not stand in its own eyes, since its key was called stolen and it goes on with it, or since there are two histories of it: nobody could take its word. And
  while it is fetching its own log after a start. `mycelium audit note` names the reason.

**Before planned work, ask for a note now:**

```bash
mycelium audit note --gateway http://NODE:PORT        # scope audit:write, or POST /gateway/audit/note
# the audit log of 10.0.0.7:8080 is at seq 1421; 3 other node(s) noted it now:
#   10.0.0.3:8080  saw it up to seq 1421 at 2026-12-27T09:30:04Z
```

Only the first 16 witnesses of a stream answer, each at most once a minute for one stream. So a member that asks without end costs every node at most 16 notes a minute for
each member that does, about 11 MB a day.

It exits 1 when no node noted it. In code: `agent.audit_note_now().await`.

**The link record.** At a rotation, and at a start whose newest record is under another key, the node seals a record of its own, target
`audit/key`, principal `mycelium`: it names the record below it, and puts the history under the new key. It is one record more a rotation.

A start that cuts an unfinished write off the end of the evidence journal, of a journal of grant uses, of grant answers, of issued calls or of the node's and clients' keys, or
of the audit's own two, says so in a record with the target
`journal/cut/{journal}`, principal `mycelium` and outcome `Error`: how many records were kept, from which byte it cut, and how many bytes. After a
crash that is expected, and nothing acknowledged was in it. Without a crash the disk has lost records: look at it
([the case](what-is-proven.md#journal-last-group-zeroed)). The journals of mandate epochs, rights, effects and knowledge have only the line in the log
(`journal: cut away a torn tail`), and so has a start that died before it sealed the record.

**Never rotate a journal under a running node.** A file moved away is noticed at the next append, which is refused. One that is copied and
shortened in place, as `logrotate` does with `copytruncate`, is **not** noticed, and its records are gone at the next start. Read the evidence journal with
its reader, and move files only while the node is stopped.

**What a start takes on.** A node goes on from its own log, and not from whatever stands in the store under its name: a record under an older key is its own only
where something under the current key is linked on top of it, or up to the last record it wrote down that it sealed. It writes that down at every look, at a
rotation or a renewal, and when it stops. **So stop a node cleanly before you give it a new key while it is down.** If it crashed, and gets a new key before it is started again,
up to ten minutes of its last records read `not_linked`. They are kept, and the sink's copy has them.

**What a node says when somebody has its key.** A record under a node's current key that it did not seal is not remembered as seen, and the node logs an `error`:
`audit: records signed with THIS NODE'S CURRENT KEY are in its log that it did not seal`. Rotate the key and
[call the old one stolen](cert-rotation.md#2-what-happens-to-a-replaced-key).

**A look costs what is new.** The first look at a stream checks each signature; a later one checks those of new and changed records, and one at a stream in which
nothing changed judges nothing. With 100 streams of 10,000 records each (226 MB), measured once on a desktop, optimised
build: the first look 62 s, one with ten new records in each stream 5.8 s, one with nothing new 1.0 s; `GET /gateway/audit` over all of them judges for 3.9 s. It runs off
the node's runtime, one stream at a time, and what it checked the next look does not check again. A checked record costs 32 bytes of memory.

### When the newest records are taken away

Any member can delete entries of the shared store, the audit records of another node too. **A record taken out of the middle breaks the chain at every reader at once. The newest ones are another matter: what
is left verifies.** What shows that they are gone:

| | Where the owner has `[persistence]`, or goes on running | Where it restarts without `[persistence]` before it seals again |
|---|---|---|
| everybody | its next record links to what is gone: `verify_error` at every reader | nothing: it takes the shortened log back from its peers, and goes on from there |
| a node that saw them, by its own memory | `seen_beyond`, in `GET /gateway/audit` and `audit_verify`: the highest `seq` it saw | the same, and [two branches](#two-branches) once the log has gone on past that `seq` |
| whoever reads a witness's note on them | the note has `missing` true; an evidence file with it does not hold | the same, and `agrees` false once another record is there |

**`seen_beyond` without a loss.** A reader that has just started may show it for a moment, until the log has come. A node restored from a backup shows it at the others until its log has passed the old `seq`.
And where a log was pruned to nothing and a member puts one old record of it back, the log reads as gone on to the checkpoint until the node seals its next record; an evidence file made meanwhile ends with 1.

A reader's own memory outlives its restart only with `[persistence]`, and covers what it had looked at, every ten minutes. Notes are written every six hours, or when
[asked for](#notes-by-other-nodes). **So records deleted within minutes, which no other node had looked at, by somebody who keeps the owner from sealing again, show nowhere.** An
[`AuditSink`](#4-export-to-an-external-siem--worm-soc-2-ws-c) has its own copy of each record it took.

### Two branches

They mean that the node signed two histories, or that somebody with its key did. No reader chooses: every record from there on
is `conflict`, `conflict_from_seq` names the place, the node logs an `error`, and `GET /stats` counts the stream in `audit_streams_in_conflict`.
Treat it as an incident until you know the cause, and compare with the sink's copy (§4).

| Cause | How to tell | How to keep it from happening |
|---|---|---|
| two processes ran with one identity | two hosts or containers with the same certificate directory | one identity, one process |
| its persistence directory was put back from an older backup | the second history begins where the backup ends | after a restore, give the node a new name |
| **it restarted without `[persistence]` before it had its log back from its peers** | the second history begins at `seq` 0, at the time of a restart | `[persistence]`; or a peer that is up. Without either, `mycelium doctor` and the start warn |
| somebody has its key | none of these | — |

**A node without `[persistence]`** asks its peers at its start how far its log goes, and until it has that, for ten seconds at most, what it is to record waits: up to 1,024
records. `audit()` answers `AuditSealed::Waiting` for such a record, and it is sealed in its turn. **Only a peer that has the log ends the wait**; one that has none of it may have
started a moment ago itself. So each start at which no peer knows the node, its first one ever too, takes the full ten seconds until the first record is in the
log. Until then `audit_waiting` on `/stats` counts what waits, and the start ends with a `warn`: `audit: no peer sent a log of this node in 10 s`. `[persistence]` spares the node the wait.

What is refused past the bound, or waits when the node stops, is in no log, and is counted: `audit_waiting_dropped` on `/stats`, with an `error` that names the first of them.
**A crash in those ten seconds loses what waits, and nothing counts it.** A member that claims to hold more of the node's log than there is makes each such start take the ten
seconds.

**A number that is too low ends the wait too early.** The node goes on at most half a second after the first number it is given. If that comes from a peer that lies, or from an honest one that has
only a part of the log itself, and the peer with the whole log connects later, the node signs a second history from there. Nothing but `[persistence]` rules that out.

**Restarting nodes without `[persistence]` one after the other.** Their logs are only in the other nodes' memory. Restart the next node only when the last one shows `audit_waiting` 0 on
`/stats` **and** has the other nodes' logs again: `GET /gateway/audit?limit=0` there lists each stream with the `count` its own node shows. Without that pause, records for which `audit()`
answered `Sealed` can be in no log afterwards, and a stream that lost its end still verifies.

If nobody sent the log in that time, the node goes on from what it has. Where its earlier records come after all, it writes over none of them that it holds, and says that they have
come: `audit: earlier records of this node have come after it began its log again without them`. Peers then read two histories, or a break.

**Ending a conflict you can explain.** On the node itself, name the point of the other history that the reader remembers, and say why there are two:

```bash
# At the reader that reports the conflict: the points it remembers.
curl -s -H 'Authorization: Bearer <audit-token>' "http://READER:PORT/gateway/audit?node=<node>&limit=0" | jq '.streams[0].conflict_points'
# → [ { "seq": 4, "content_hash": "9f86…", "seen_at_ms": 1767… } ]

# At the node (scope identity:write):
curl -s -X POST -H 'Authorization: Bearer <identity-token>' -H 'Content-Type: application/json' http://NODE:PORT/gateway/audit/branch \
     -d '{"branches":[{"seq":4,"content_hash":"9f86…"}],"reason":"restarted without [persistence] on 27 December"}'
```

`mycelium audit branch --seq 4 --hash 9f86… --reason "…"` does the same. A witness's note that does not agree is such a point too.

That seals a record, target `audit/branch`, with the points, the reason and who asked. It ends the conflict at every reader that remembers a point it names, or an
earlier one that reader saw in the same history. **Readers can remember different points, and no node knows them all: ask each reader for its `conflict_points`.** Up to sixteen go in one record. **It hides nothing**:
`explained_branches` lists it from then on, and `audit_verify` answers with `explained_branch`, never with a plain yes; an evidence file's report says *explained branch at seq n*. A second history that nobody explained is a
conflict again.

**A thief with the node's key can do the same.** It has to name the branch openly to do so, and once the key is called stolen from a time before that, the record counts for
nothing and the conflict is back.

**What takes the places.** A reader remembers eight histories of a stream that are there at once. Whoever holds the node's current key can fill them with runs that link to
nothing, before the reader's first look too, and then a new history is not remembered: `audit_streams_full` on `/stats`, and a `warn`. The remedy is the same: a new key, and
the old one called stolen, which gives the places back.

### After the fleet's CA was replaced

A certificate is judged as of its own issue, under the CAs a node trusts now. While a node trusted the old CA it kept the certificates of the
records it held, and those records keep their standing. The dropped CA makes nothing new count, whoever has its key.

**What is lost, and how to keep it.** A node that joins after the old CA was dropped, and one without `[persistence]` that restarted since,
cannot check the records signed under it: `signer_unknown`. There is no setting that lets a node trust an old CA for history alone. So
**before you drop the old CA, let every node that must be able to check the history be up, with `[persistence]`, for one look (ten minutes), or export the history with its
certificates (§4)**.

### A file that proves itself

For an auditor who has no node:

```bash
mycelium audit evidence --node 10.0.0.7:8080 --out orders.evidence --gateway http://NODE:PORT   # scope audit:read, or GET /gateway/audit/evidence?node=…
mycelium audit verify orders.evidence --ca ca-cert.pem                                          # anywhere, with no node and no network
```

The file holds the records and checkpoints of one stream, the certificates of the keys that signed them, the revocations, and the notes with the witnesses' certificates. `verify` needs
that and the CA's certificate, **which the auditor must get from the operator and not with the file**. It reads nothing else. Where the fleet has had two CAs, give both, `--ca ca-cert.pem --ca old-ca-cert.pem`:
the report names the CA of each signer, and what stands under one that was not given is `signer_unknown`, not forged.

| Exit | Meaning |
|---|---|
| 0 | every record in the file stands and follows on from the one before it. **On what basis is in the report**: `own_word` is exit 0 too |
| 3 | as 0, and the node has [explained a second history](#two-branches): read which, and why, before you rest on it |
| 1 | something does not stand, records are missing in between or at the end, or a witness saw another record |
| 2 | it is no evidence file, it is cut short or over the limit, or no CA certificate was given |

"The node's current key" in this report is the newest key in the file, since the file is all there is.

**What leaves the fleet with the file.** Every record of the log: who did what to what and when, with the details. The certificates of the node and its witnesses, with their addresses, and the revocations with
their reasons. And with each witness's note the names of the other nodes it noted in the same record, up to 64, and how far their logs went. The command says so each time. Nothing can be taken out of a file without `verify`
saying so: **whoever must not learn all that must not get the file.**

`verify` reads the file into memory whole, up to 256 MiB; `--max-mib` allows more. It reads plain files, and no device or pipe.

**What a file cannot show, the report says each time.** Above all: whoever makes the file can leave out the end of the log, a key that was called stolen since, or a note that disagrees. **Ask a second node for the
same file and compare the last seq and its hash.** Nor can it show that the witnesses tell the truth, that the stated time of a theft is right, that all that happened was recorded, or anything
at all if the CA's own key was stolen.

### `verify_error`

`audit_verify` reads the whole stream and answers how many records stand on each basis, or names
the **first** offending `seq`:

| `verify_error` | Meaning | Likely cause |
|---|---|---|
| `BadSignature { seq }` | a record's signature failed | the record was edited, or signed by the wrong key |
| `BrokenLink { seq }` | `prev_hash` ≠ predecessor's content hash | a record was edited or removed |
| `SequenceGap { expected, found }` | seq not contiguous | a record is missing or reordered |
| `WrongOwner { seq }` | record claims a different node | a forged or misfiled entry |
| `UnknownSigner` | this node lacks the stream owner's key | owner's `sys/identity/` not yet learned, or unshared CA |
| `Unattested { seq, why }` | the record is signed, and does not stand | `why` is the basis in the table above |
| `Conflict { seq }` | two branches from there on | the node signed two histories, or somebody with its key did |

**A `verify_error` other than `UnknownSigner` and `Unattested … SignerUnknown`, on a stream you did not intentionally prune, is a
trust-boundary incident.** Capture the stream, the `verify_error`, and the
offending `seq`; the content hashes let you cite exactly which record changed.

To cite a specific event in an external report, record its `content_hash` — it is
stable for the logical record and changes if any field is altered.

## 3a. A record by its hash (the span's reference)

A span (adopter-surface Y4, [`span-export`](../features/span-export.md)) carries a record's content hash and nothing
of what the record says. The record stays on the node that wrote it, and is read there by that hash, under
`audit:read` (feature `compliance`):

```bash
# The span's mycelium.source says which: mycelium.decision → decision, mycelium.evidence.* → evidence.
curl -H 'Authorization: Bearer <audit-token>' \
     "http://NODE:PORT/gateway/records/evidence/$HASH"
curl -H 'Authorization: Bearer <audit-token>' \
     "http://NODE:PORT/gateway/records/decision/$HASH"
```

`$HASH` is the span's `mycelium.record_sha256`: 64 lowercase hex characters; anything else is `400 bad_hash`. Found
(`200`):

```json
{ "schema": "mycelium.record/1", "sha256": "…", "kind": "evidence", "found": true, "source": { "from": "journal" },
  "record_b64": "…", "record": { … },
  "verification": { "hash": "matches",
                    "chain": { "state": "referenced", "seq": 41, "linked": true, "reference_content_hash": "…",
                               "citing_records": 1 } } }
```

**Verifying it.** Two checks, the second for evidence only:

1. **The bytes are the record the span named.** Decode `record_b64` and take SHA-256 over it: it is `$HASH`
   (`sha256sum`, or `verification.hash: "matches"`, which the node computed — recompute it rather than trust it).
   `record` is the same bytes parsed, for reading.
2. **An evidence record is the one this node enforced.** `verification.chain` is the reference record in this node's
   signed, hash-linked audit stream whose `journal_sha256` is `$HASH`: `referenced` with its `seq` and `linked` —
   whether it is in the stream's verified segment, and `standing`, the reference record's own (§3) — and its `content_hash`, which `GET /gateway/audit` lists;
   `not_referenced` when no reference cites it (the stream pruned to a checkpoint past it, §5). When more than one
   record cites the hash, one in the verified segment is named (`citing_records` says how many). A decision record's
   chain is `not_chained`: the decision trace is best-effort and nothing seals it.

**Where it is read from.** Evidence: the node's evidence journal (`with_evidence_journal`), which loses nothing it
acknowledged. A decision: the **sinks registered with the route** — the agent's own (`with_decision_trace`, registered
as `agent`) and any other the embedder registers (`GossipAgent::with_decision_record_source(label, sink)`: a stem
provisioner's, an activation hook's) — read through each sink's record-index tap, so the route never takes a sink's
lock and never makes a decision point drop a record; then the trace the embedder declares it writes as it drains a sink
(`GossipAgent::with_decision_trace_file`, a `decisions.jsonl`; a line that is not a JSON object is skipped, as `mycelium
explain` skips it, a `\r` is part of a line ending only before a `\n`, and a line over 1 MiB is skipped and
counted). Each registered sink pushes a copy of every record it keeps into a ring of its own that holds the newest 4096
(and at most 4 MiB of them by the sink's estimate), the oldest let go — so the newest are there whether or not anyone
has read; the route's index holds the newest 4096 records (4 MiB of their lines) and is not emptied by a drain. The
memory held per registered sink is bounded by twice that. Labels are unique, and a sink stays registered for the
agent's life. **A sink not registered is not searched**, and the answer says so
(`unsearched`).

**Not found (`404`).** `not_found` is the one meaning the node can give, else `undetermined` with `cannot_rule_out`,
`searched` (the counters), and `unsearched` (what was not read):

| Meaning | Decision (always `undetermined`) | Evidence |
|---|---|---|
| `not_written` | possible when no sink is registered, a registered sink has dropped records (`searched.index.sources[].dropped`, by reason — a dropped decision was kept nowhere), or the declared trace file does not exist yet (a missing file is not an empty trace) | alone when no journal is attached: this node writes no evidence |
| `evicted` | possible when no sink is registered, the index let records go (`searched.index.evicted`), or a registered sink kept records the index never received (`missed`: kept before it was registered, or a tap copy dropped) | possible when the journal truncated records **at this open** (`searched.journal.truncated_at_open`) |
| `not_searched` | always: the record may be in a sink not registered with the route | — |
| `never_existed` | always possible, never alone: *never existed* is not knowable for a decision | alone when the journal, **as opened**, holds no such record and lost none at this open |

**Scope.** The evidence answer covers the journal as this node opened it: a repair at an earlier open (a crash, a
torn tail cut away, then a clean restart) or a journal moved to another path is not known, so *never existed* means
*not in this journal since it was last opened*. Each node's journal is its own: a hash from another node's span is
`never_existed` there. The decision answer covers this run: the index lives in memory.

**Cost.** An evidence read scans the journal, a page at a time, and reads the node's audit stream once for the
citing record; a decision read hashes the copies that arrived since the last read (at most 4096 per sink) and, when a
trace is declared, scans it a line at a time. Both run off the async workers.

---

## 4. Export to an external SIEM / WORM (SOC 2 WS-C)

Attach an `AuditSink` and every sealed record is streamed to your external store on a
background drain task, **off the write path**. The in-cluster hash-chain stays
authoritative; the sink is the long-term / tamper-evident mirror.

```rust
use mycelium::{AuditSink, NodeId, SignedAuditRecord};

struct SiemSink { /* your client / buffer */ }
impl AuditSink for SiemSink {
    fn export(&self, rec: &SignedAuditRecord) {
        // push rec.encode() to your SIEM/WORM. Runs on the drain task — keep it
        // non-blocking (buffer, or spawn_blocking your own IO).
    }
    fn certificate(&self, node: &NodeId, record: &[u8]) {
        // keep it beside the records: it shows whose key signed them.
    }
}

agent.with_audit_sink(std::sync::Arc::new(SiemSink { /* … */ })); // before start(); needs [tls] or start() refuses
```

**Keep the certificates with the records.** `certificate` is called with the certificate record of each key the node signs with, before
the first record under it, and again after a restart. An archive without them proves nothing once the fleet is gone. To check an
export: `AuditSigners::from_certificates(&node, &ca_certs, &certificates)`, with the CA certificate the records were signed under, the old one
too where there were two, then `verify_linked`. That checks signatures and links. **It cannot tell a stolen key's records from the
node's**, since an archive holds no word on when a thing was seen.

Semantics: the drain channel is bounded (4096); if your sink can't keep up, the **mirror** copy is
dropped with a `warn!` — never the chain record, which you can always re-export from
`sys/audit/`. So a slow sink degrades to "re-export from the chain", never to lost audit data.
Every record the sink did not receive — the channel full or closed, or still queued when the drain
stops at shutdown, or a sink attached after `start()`, which has no drain — is counted on `/stats` as
`audit_sink_unmirrored` (#989). Not counted: copies still queued when `export` panics (the drain
ends) or when `shutdown_with_timeout` aborts the drain. A record kept by the store can still be lost
at a restart if its WAL append was dropped (the WAL's `dropped_appends`). Alert on the counter and
re-export from the chain from the first missing `seq`. That is what the guarantee
[`audit.sink`](../reference/guarantee-catalogue.md#audit.sink) promises since rev 2
([deprecations §225](../guide/deprecations.md)): a best-effort mirror whose losses are counted, not
every record mirrored. Since rev 3 (its [upgrade note](../guide/deprecations.md#245-a-slot-of-the-audit-stream-that-holds-anything-but-this-nodes-record-is-never-sealed-at-auditsink-rev-3-promises-one-record-per-seq-2450-995)) it also promises **at most one record
per `seq`**: a held slot is never sealed at, and with `[persistence]` each record is in the node's head journal,
fsynced, before the sink sees it, so a restart never signs another record at its `seq`. A record a planted value
superseded at its key reaches the sink and is in no store; the next record links to it, so the export is one chain
and `verify_linked` reads it whole. The drain fsyncs the journal once per record, one record at a time: a burst of
seals faster than the disk's fsync rate fills the drain's channel (4 096) and raises `audit_sink_unmirrored`.
**Without `[persistence]` the promise says nothing across a restart:** the node
then resumes from what its store holds, and a slot that reads empty — a write lost with the process, or a tombstone
swept — can have its `seq` signed again. How long a tombstone protects a slot is not the delete's to measure: the
sweep removes a tombstone once its own stamp is older than `default_ttl` × `propagation_window_secs` × 10 seconds,
and the stamp is the deleter's choice — just past the record's, so an old record's tombstone can be swept at once.
**Restoring the persistence directory from an older backup** rolls the head journal back with it, so the seqs offered
since that backup can be signed again. A consumer that receives a second record at a `seq` it holds should keep both
and treat it as an incident.

## 5. Retention — checkpoint, export, prune (SOC 2 WS-D)

Audit records are normal replicated KV entries; the trail grows unbounded. Pruning a hash
chain is **not** as simple as deleting old keys: verification runs from genesis, so removing
record 0 makes the whole stream read `SequenceGap`. A **signed checkpoint** fixes this — it
attests a trusted mid-chain boundary, so pruned-below records verify from the checkpoint
instead of genesis.

The scheduled retention flow (run it from a maintenance task, e.g. daily):

```rust
// 1. Records are already mirrored to your WORM/SIEM by the AuditSink (§4).
// 2. Seal a checkpoint at the current boundary:
let (seq, _prev) = agent.audit_checkpoint()?;          // sys/audit-checkpoint/{node}/{seq}
// 3. Prune this node's records below the newest checkpoint (irreversible locally):
let pruned = agent.audit_prune_to_checkpoint();
```

- **A node prunes only to a checkpoint it made itself**, under its current key, and only where the record below the checkpoint is the one
  in its own chain. It remembers which it made; a checkpoint a thief signed with an older key, or that a member planted, deletes nothing. So
  after a restart without `[persistence]`, or after a rotation, make a checkpoint first: `audit_prune_to_checkpoint()` returns 0 until then.
- The checkpoint lives under a **separate** prefix (`sys/audit-checkpoint/`), so pruning
  `sys/audit/` never touches it.
- `audit_verify(node)` now resumes from the newest covering checkpoint automatically; the pruned
  stream still verifies. Full genesis verification remains possible **offline** against the
  exported WORM archive.
- Export **before** you prune — pruning is irreversible on the node. For 7-yr-class HIPAA
  retention the WORM archive is the system of record; the in-cluster trail is the hot window.

Do **not** hand-delete `sys/audit/` keys without a covering checkpoint — verification will fail,
by design (the chain is meant to notice).

---

## 6. Failure modes

| Symptom | Cause | Fix |
|---|---|---|
| no `sys/audit/` entries under `compliance` | `GossipConfig::tls` unset → `audit()` errors (and with a sink attached the node does not start at all) | enable TLS; check logs for "set GossipConfig::tls" |
| `/gateway/audit` → 403 | token lacks `audit:read` | grant the scope (or `*`) on the token |
| `verify_error` `UnknownSigner` | owner's identity key not learned | confirm peering + shared CA; the key arrives via `sys/identity/` gossip |
| `verify_error` `BrokenLink`/`BadSignature` | records tampered or store hand-edited | treat as an incident; cite the offending `seq` + `content_hash` |
| `notes` of a stream is empty for longer than the interval | the fleet has one node, the others are built without `compliance` or have `audit_witness_secs = 0`, or the stream has only notes in it | ask for a note with `mycelium audit note`: it says why each node did not |
| a note with `missing: true`, or `seen_beyond` on a stream | records at the end of the log are not here: deleted, or not come yet | if it stays so for more than a minute, treat as an incident ([what shows it](#when-the-newest-records-are-taken-away)); or the member does not tell the truth: compare with the sink's copy and the other witnesses |
| a note with `pruned: true` | its record lies before what is held: the node pruned its log | nothing |
| a note with `agrees: false` and `missing: false` | that member saw another record at the seq: the node's log was replaced after it, or the member does not tell the truth | treat as an incident: compare with the other witnesses and the sink's copy |
| records read `signer_unknown` | their certificate is under a CA this node does not trust: usually the fleet's earlier CA, for a node that joined later or restarted without `[persistence]` | read them on a node that was up while that CA was trusted, or check an export with the old CA's certificate (§4) |
| `audit_streams_in_conflict` above 0 on `/stats`; an `error`: `audit: two branches of this node's audit stream both have support …` | the node signed two histories (a directory put back from an older backup, two processes with one identity, a restart without `[persistence]` and without a peer), or somebody with its key did | find the cause ([two branches](#two-branches)); compare with the sink's archive from `conflict_from_seq` on; if you can explain it, say so with `POST /gateway/audit/branch` |
| `audit_streams_full` above 0; a `warn`: `audit: this node remembers points of 8 separate chains …` | a stream falls into more than eight runs that link to nothing: records deleted, or planted by a holder of the current key | look at the stream; until it is one chain again, new runs are judged without this node's memory |
| `audit_waiting_dropped` above 0 on `/stats` | the node started without `[persistence]`, and stopped, or was given more than 1,024 records, before its log had come from its peers | the `error` in the log names the first; give the node `[persistence]` |
| `doctor` or the start warns: `this node keeps an audit log and has neither [persistence] nor a peer to dial` | after a restart it would begin the log again at 0 | `[persistence]`, or a bootstrap peer |
| an `error`: `audit: records signed with THIS NODE'S CURRENT KEY are in its log that it did not seal` | somebody has the node's key | [replace it](cert-rotation.md#2-what-happens-to-a-replaced-key) and call the old one stolen |
| after a crash and a new key, the last records read `not_linked` | the node had not written down how far it had sealed when it crashed | keep them; compare with the sink's copy. Stop a node cleanly before giving it a new key |
| "record N, at byte M, is not what was written", at a start or a read of a journal | the file was changed, the disk is failing, or the file has an older or a later format | keep the file; put a good copy in its place, or move it away knowing what the node then forgets. The records before N are good |
| `start()` refused: "the audit history journal cannot be read" | `{base_path}/{node}/audit/history.journal` holds an entry that does not decode | keep a copy; restore the file from a backup, or remove it knowing that this node forgets what it saw, and that history under an ended key may then read `not_linked` |
| `audit_prune_to_checkpoint()` returns 0 | no checkpoint of its own that this node remembers, under its current key | make one with `audit_checkpoint()` and prune again |
| trail not shrinking | by design — no time-eviction of live keys | export + size the store; see §4 |
| `audit()` errors "the store did not keep the sealed record"; `governance_unaudited` rising | the live-entry cap (`max_store_entries`) refused the record's new key — nothing was sealed, and the head is put back so no gap is left, unless another seal moved it in between (then `audit_verify` reports a `SequenceGap` at that slot) (#989); also an oversized `detail`, refused in any configuration; `audit.chain` reads `not_configured` on a capped node | raise or remove the cap (`0` = none); keep `detail` small |
| `audit_verify` reports a gap at a slot holding a non-record value; `audit()` errored with "a newer value at its key" | a member planted a newer value at `sys/audit/{node}/{seq}` while the node sealed there; the seal answered an error and the record went to the sink only. The slot is held: no seal takes its `seq` again, after a restart either | treat as an incident; the sink's record at that `seq` is the superseded one, and the chain links across the slot by hash |
| `audit_held_slots` above 0 on `/stats`; at `start()`: `audit: slots of this node's stream are held …` | a slot of the node's stream holds something that is not its record — a planted value, bytes that do not decode, a record naming another seq or node — or a tombstone (a member deleted a record). None is sealed at, since the node may have signed and offered a record there | treat as an incident; read the slot's value (`agent.kv().get(&mycelium::audit_key(&node, seq))`) and compare the sink's archive at that `seq` |
| at `start()`: `audit: this node's journals are ahead of its stream …` | the node sealed records that its store does not hold — a write lost at a crash, records deleted and their tombstones swept, or a pruned stream whose checkpoint was removed; sealing resumes past the journal | compare the sink's archive with `sys/audit/`; the sink holds the missing records |
| `start()` refused: "the audit head journal cannot be read" | `{base_path}/{node}/audit/head.journal` holds an entry that does not decode | keep a copy; restore the file from a backup, or remove it knowing the node then resumes from its store alone. `mycelium doctor` names the same refusal, in the same words (stage `preflight`, field `persistence`), without starting the node |
| `audit_skipped_runs_overflow` above 0 on `/stats` | skipped slots were counted without being kept as runs: one count for each run left out of a full list (1 024 runs each for unverified and held slots), and one for each seal whose look-ahead went past 256 runs — slots interleaved so finely (records and held values alternating) that the bounded lists cannot keep them | treat as an incident (an interleaved plant); `audit_unverified_records` and `audit_held_slots` stay exact, but a slot not kept as a run may be counted again if a later seal steps over it |
| `audit_linked_across_gap` above 0 on `/stats` (as last computed: at start and at each read of the stream segment by segment), or `linked_across_gap` in `GET /gateway/audit` `segments` / `GossipAgent::audit_segments` | records of the node whose predecessor the store does not hold — superseded by a planted value, deleted by a member, or lost at a crash — linked by signature, not by hash | treat as an incident; compare the sink's archive at the gap's `seq`s |
| `audit_sink_unmirrored` rising on `/stats` | the sink is slower than sealing (4096 queued), or records were queued at shutdown; or the head journal did not acknowledge one record (a `warn`: `audit export: the head journal did not acknowledge the record (transient) …`; `audit_head_journal_failed` stays `false`), which withholds only that record and mirroring continues, no restart needed — a lost acknowledgement can hide a poisoning on the same append, and the next record's refusal then raises the flag; `audit_head_journal_unacknowledged_streak` counts such records in a row, and at 3 `audit_head_journal_stalled` is set (next row); or the head journal refused an append (`audit_head_journal_failed` is `true`), and every record is withheld until the journal has been started anew | re-export the missing `seq`s from `sys/audit/`; make `export` non-blocking; for a slow disk (an fsync over 5 s loses the acknowledgement) look at the volume; for the refused journal, see the next row |
| `audit_head_journal_stalled` `true` on `/stats`; an `error`: `audit export: the head journal has not acknowledged N records in a row …` | three or more records in a row got no acknowledgement from `{base_path}/{node}/audit/head.journal` — each fsync took over 5 s, then the queue filled: the disk may be hung. Nothing is mirrored while it lasts; the writer is not known to be poisoned, so `audit_head_journal_failed` stays `false`. The next acknowledged record clears it (and `audit_head_journal_unacknowledged_streak`) and mirroring resumes; a refused append instead clears both and sets `audit_head_journal_failed` (next row), since a refusal is an answer and the disk is not hung | look at the volume (a hung mount, a saturated device); once it answers no restart is needed; re-export the withheld `seq`s from `sys/audit/` |
| `audit_head_journal_failed` `true` on `/stats`; an `error`: `audit export: the head journal refused an append …` | an append to `{base_path}/{node}/audit/head.journal` failed (disk full, I/O error), or its writer is gone. The journal's writer is poisoned or gone, so no record is offered to the sink until the journal has been started anew — failing closed: the sink never receives a record whose seq the journal does not hold. **The node starts it anew by itself:** the first record that comes at least 1 s after the failure (2 s, 4 s … 60 s while it fails again) replaces the file by a fresh one holding the last entry it had acknowledged; no copy of the old file stays, so take one first if you want to look at it. The flag clears when the fresh file takes an append. **Only over its own journal:** with the directory or the file missing (a volume unmounted), or another file of that name there (one that a start without the volume left under the mount point), it stays down and says so, rather than go on in another journal on another disk. It knows its file by device and inode, so a volume that comes back under another device number needs a restart; on a platform that is not Unix it knows it by name only | look at the disk, and see that the volume is mounted; no restart is needed, and none helps while the disk refuses. Then re-export the records the node names: `warn` `audit export: the head journal was started anew …`, the lowest and highest `seq` not offered (`from`, `to`) and how many (`records`). Stopped while the journal was down, the node names them when it starts: `this node's chain goes past its head journal …`, or `this node's head journal holds no record …` where not one was ever acknowledged. While it is down each record is counted in `audit_sink_unmirrored` and only the tries are logged. With no new audit record nothing is tried |
| at `start()`: `audit: the persisted stream stops verifying at …` | a record in this node's own persisted stream did not verify (planted, edited, or signed by a key since revoked — see §1 on rotate-and-revoke) — the head resumed after the verified prefix and the next seal overwrote it | treat as an incident; the log names the `seq`; the overwritten bytes survive in `snapshot.bin`/`wal.bin` only until the next periodic snapshot compacts them — copy the persistence directory first |

---

## 7. `/gateway/transparency` — revocation proofs

Key **revocations** get their own tamper-evident surface: a Merkle transparency log over
each node's validated revocations, of keys it retired and keys it called stolen, served at `GET /gateway/transparency` (scope
`transparency:read`; `compliance` feature). It answers a different question from §2's audit
trail — not "what happened" but "**can I prove this key was revoked fleet-wide, without
trusting the server that told me?**" With the root from a signed checkpoint, yes; from the answer alone, no.

Two modes:

```bash
# Head mode (no query) — every node's revocation-log Merkle root + count:
curl -H 'Authorization: Bearer <transparency-token>' \
     'http://NODE:PORT/gateway/transparency'
# → { "nodes": [ { "node": "10.0.0.7:8080", "root": "<64-hex>", "count": 3 }, … ] }

# Inclusion-proof mode (?node=&key=<64-hex of the revoked verifying key>):
curl -H 'Authorization: Bearer <transparency-token>' \
     'http://NODE:PORT/gateway/transparency?node=10.0.0.7:8080&key=<64-hex>'
# → { "node": "…", "revoked_key": "…", "included": true,
#     "root": "<64-hex>", "leaf": "<64-hex>", "index": 1,
#     "proof": [ { "sibling": "<64-hex>", "on_right": true }, … ] }
```

**What it proves.** The inclusion `proof` is the Merkle audit path from the `leaf` (the revocation record's hash) up to the `root`. Recompute
the root from `leaf` + `proof` and check that it equals `root` (`transparency::verify_inclusion`). That shows one thing: this leaf is in the
list that has this root. **It does not show that the answer is honest.** A server that lies can make up a list, its root and the path.

The root gets its worth from a second source. Each audit checkpoint a node signs (§5) carries the root and the count of its revocation list
at that time (`revocation_root`, `revocations`). Compare the answer's `root` and `count` with the node's newest checkpoint, or with the answer of a
node you trust. `included: false` means that the node that answers has no validated revocation for the key, or says so.

The head `count` is also the cheap fleet-wide sanity check: if nodes disagree on a node's
`root`/`count`, revocations haven't fully propagated yet (or one view is partitioned).

*Code: `src/agent/http/compliance.rs::gw_transparency`, `src/agent/transparency.rs`
(`inclusion_proof`, `revocation_head`, `verify_inclusion`), `src/agent/revocation.rs`.*

---

## 8. Proving a guardrail stopped an agent

When a node runs the `mycelium-guardrails` **Tier-C** invoke gate (feature `compliance`),
every *unauthorized* invocation it blocks is sealed as an `Invoke`/`Denied` record into
**this same** per-node, signed, hash-chained audit trail (§1) — verified caller as
`principal`, the RPC kind as `target`. So "prove agent X was stopped from doing Y" reduces
to reconstructing and re-verifying that chain and citing the sealed denials.

The [`prove_denials` / `narrate_proof`](../guide/16-guardrails.md#proving-a-guardrail-fired)
tool (guide 16) does exactly that — for a compliance officer, the flow is:

```rust
use mycelium_guardrails::{prove_denials, narrate_proof};
// provider = the node that ran the gate; caller = the agent you want to prove was stopped.
let proof = prove_denials(&any_node, provider.node_id(), Some("10.0.0.3:8080"));
for line in narrate_proof(&proof) { println!("{line}"); }
```

It pulls `provider`'s stream, runs the full §3 chain verification (`chain`, how many records stand on each basis, or
`verify_error`), and lists every matching sealed denial with its citable `content_hash` and its standing.
**Any node can run it** — the audit chain gossips fleet-wide, so a neutral third party
proves the denial exactly as the provider would.

**Read the claim honestly** (the tool prints this framing itself): it proves the provider
*tamper-evidently sealed stopping* those specific calls — **provable-stopping**, not a
global "X could not have done Y *anywhere*." The [honest limits](../guide/16-guardrails.md#proving-a-guardrail-fired)
carry straight over from §3: the chain is **per-node**, so absence in one provider's chain
is not proof of absence elsewhere; only *guarded* capabilities that reach the gate seal
denials; and if the chain doesn't verify, the proof is **voided**, not asserted. Verify the
underlying chain with §3 before citing any denial.

*Code: `mycelium-guardrails/src/verify.rs` (`prove_denials`, `narrate_proof`),
`mycelium-guardrails/src/guard.rs` (the sealing gate).*

## 9. Mandate lifecycle — three endings, recorded apart

An appointment can end three ways, and they are **separate events** on purpose:

| Event | Says |
|---|---|
| `RoleExpired { term, at_ms }` | the term reached the end of its window |
| `PermissionWithdrawn { term, by, at_ms }` | the establishing authority took it away — and **who** |
| `OutstandingOperationsInvalidated { epoch, at_ms }` | work authorised under an older epoch is void |

**A term that ran out is not a term that was taken away.** Folding them into one "ended" event
destroys the distinction an auditor most often needs, and only the second carries an actor.

When a fenced write is refused because the holder was replaced, the error is
`MandateRevoked { refname, expected, found }` inside an I/O error — **not a conflict**. If your
tooling classifies it as a conflict it will advise the holder to re-read and retry, which refuses
forever. See [guide 21 · Mandates](../guide/21-mandates.md).

**Strict eligibility — what the operator owns** (2.26.0; only where the embedding application decides
incumbency rules with `mandate::eligibility::ready` over the shipped appointment-stream source,
`mandate::history_source`, feature `tls`). The substrate decides from the appointment stream the appointing
authority publishes in the knowledge layer; three facts about that stream are operational:

- **Publishing.** The authority chains each head from its *own* previous head, one appointment per head.
- **Key revocation.** A reader whose checkpoint is on a head signed under a since-revoked key vouches for
  nothing until it holds a head under a current key; older heads under a revoked key stay attributable.
- **Forks.** A stream the reader has seen fork vouches for nothing; forks are held in memory, so a restart
  forgets them.

A successor held with `eligibility unknown: …` (`NotReadyStrict::HistoryUnknown`) is the source failing
closed, not a refusal: check that this node's reader holds a current-key checkpoint for the stream, that the
appointment records the walk names can be fetched, and that the stream has not forked. `not eligible: …` is a
rule saying no. The rule table and the trust walk are in [guide 21 § Eligibility](../guide/21-mandates.md).

## 10. Evidence export — what a gap looks like to the consumer

Authorisation evidence does **not** live in this gossiped chain. A decision or an execution goes
to a **node-local evidence journal**, fsynced and never gossiped (what can be missing is below); only a hash-bearing reference
enters the tamper-evident chain. That is deliberate: the chain reaches every node and the evidence
is not for every node. A reader cross-checks what was exported against what the chain attests.

What an operator has to get right:

- **Attach a journal, or the node records nothing.** A node with an action evaluator and no journal
  enforces and records nothing. It warns at attach time; treat that warning as a failed deployment.
- **The profile decides what a recording failure does.** `Strict` refuses the dispatch when evidence
  cannot be recorded — enforcement and attribution stand or fall together. `Lenient` proceeds and the
  evidence says it was produced under a profile that does not gate: weaker, and **legible as weaker**.
- **Records can be missing, and neither a cursor nor a `seq` shows it.** Read beside an export, all from the node's start:
  - `/stats` `evidence_refusals_not_recorded` (`mycelium_evidence_refusals_not_recorded_total{reason}`): refusals answered
    after their presenter had more than 600 refused in that minute (`rate`), or while 32 others waited for the disk (`queue_room`).
    The journal and the chain hold nothing of them. Somebody who is refused, or permitted, often enough can bring this about on purpose. **Whose they
    were** is in `GET /gateway/audit`, `refusals_not_recorded`: the 64 presenters with the most at the gateway's doors and the 64 at the provider's, each with its counts; and in the
    journal, as a line in `checked` of the presenter's next record.
  - The chain's references (`ae:…`) whose `evidence` is not `on_disk`: `unknown` where the disk did not answer in time (also
    `/stats` `evidence_append_timeouts`), `not_established` where a write failed. The decision was made and its record may
    not exist: a refusal's under either profile, and under `Lenient` a permit's too.
  - The log: a `warn` `AE: …` for each record that could not be established.

  One gap shows nowhere: up to 32 refusals answered just before a crash, or before a shutdown that ran out of time, whose records had
  not reached the disk. While that disk does not answer, a stop takes its full bound (5 s by default).
  Under `Strict` no action was dispatched without its record on disk.
- **A cursor makes a re-read safe.** Exporters read the journal through a
  durable cursor. A re-read after a lost cursor re-sends the same record ids with byte-identical
  bodies, which is why each record carries its **own event time** rather than its read time. A
  consumer that receives the same id with a different body must refuse it.

Coverage travels with the evidence as a field. `coverage.complete: false` names the routes the
enforcement point does not see. **Never read silence as an all-clear.**

### Gaps, skipped slots and kept records (post-360 plan row Q)

- **Seqs may jump.** A seal skips a slot that a record the node cannot verify occupies (kept, never sealed over) and
  links across it by hash. The contiguous verifiers — `verify_chain`, `verify_chain_keys`,
  `verify_stream_from_genesis` — require `seq = previous + 1` and report such a jump as `SequenceGap`. **An external
  verifier of an `AuditSink` export should use `verify_linked(records, node, keys, anchor_seq, anchor_prev)`**, which
  follows the hash links (the rule the node verifies itself by) and returns which records verify and which do not.
- **A planted run never stops sealing.** When records of the node it cannot verify occupy the slots after the chain
  head, the seal finds the first free slot outside the audit lock — one ordered pass over the stream; the lock is held
  only for an O(1) check of the head's slot per attempt — seals there, links by hash, and reports the run with the
  other unverified records. Garbage, a record naming another seq or node, and a tombstone are not free
  either: such a slot is held, stepped over the same way and counted (`audit_held_slots`); only a slot with nothing
  at its key is sealed at. The look-ahead costs one O(1) lookup per occupied slot, not a
  read of the stream, and scan-then-recheck is retried at most 8 times before the free slot is found under the lock
  (the race reported); a seal never refuses and never loops unbounded.
- **Kept, unverified records stay until an operator removes them.** Neither recovery, sealing nor
  `audit_prune_to_checkpoint` deletes them. To remove them: read the seqs from `GossipAgent::audit_segments(node)`
  (`unverified`), or `GET /gateway/audit` (`segments.unverified_seqs`); keep a copy as evidence; then delete each with
  the embedded API, `agent.kv().delete(mycelium::audit_key(&node, seq))` (the gateway's KV routes refuse the owned
  `sys/` namespaces). Removing them clears the unverified report at the next restart. It does not free the slots:
  the tombstone a delete leaves still holds each one (the node may have signed a record there), so no seal
  takes it and it is reported held instead, until the sweep removes the tombstone (by its own stamp, which is the
  deleter's: see §4). Under `[persistence]` the head journal keeps the seqs the node offered either way.
- **A pruned stream whose boundary record was removed** anchors at the newest checkpoint below its first record, so
  numbering resumes at that boundary — not at genesis, among exported and pruned slots.
- **The anchor.** `verify_linked` takes the anchor `(seq, prev_hash)` from the caller: take it from a checkpoint whose
  signature you verified (`SignedAuditCheckpoint`), or `(0, [0; 32])` for genesis.
- **Residual, with `require_identity_proofs` explicitly off (the default until post-360 row S; `deprecations.md` §41):** a key poisoned into a node's identity set can sign an
  audit checkpoint for that node that replaces the genuine one by LWW and so steers where its stream is anchored. This
  is pre-existing in kind (the identity-poisoning residual); a peer's write into `sys/audit-checkpoint/{node}/` now
  trips the `sys/` tripwire, so it is counted.
