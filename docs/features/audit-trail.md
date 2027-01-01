# Audit trail and audit export

## What it is

In a build with `compliance`, the gateway seals each governance action it takes into a per-node, hash-linked audit
chain, signed with the node's identity, so an edited or missing record is detectable. The chain is replicated KV
under `sys/audit/`. An external sink mirrors sealed records to a SIEM or WORM store, keeping the original bytes,
best-effort — a record it did not receive is counted (`audit_sink_unmirrored` on `/stats`) and stays in the chain —
and a signed checkpoint lets old records be pruned while the remaining chain still verifies. The evaluator's
decisions reach the chain only as references to the [evidence journal](evidence-journal.md).

A signature shows which key signed a record and not when. So each record has a **standing** and what it rests on: the node's current key, a link by that key,
this reader having seen it while its key was good, or the node's own word after a theft. A record that does not stand comes with the reason, and two
branches with support are a conflict, until the node explains the second one in its log. `GET /gateway/audit` and `audit_history` give it for each record
([the table](../operations/audit.md#3-verifying-evidence)).

Other nodes note each stream every six hours in their own ([notes](../operations/audit.md#notes-by-other-nodes)), so after a theft there is more than the node's own word. And
`mycelium audit evidence` writes a stream to a file that somebody with only that file and the CA's certificate can check, with no node and no network:
`mycelium audit verify` ([a file that proves itself](../operations/audit.md#a-file-that-proves-itself)). It says what the file does not show.

## When to use it, and when not

- **Use it when** you must show who changed the fleet's governance and that the record was not edited afterwards,
  for example under SOC 2.
- **Not when** you need a record of every call's content: the chain holds governance actions and evidence
  references, not payloads, and a slow sink drops its mirror copy, never the chain record
  ([audit § 4](../operations/audit.md#4-export-to-an-external-siem--worm-soc-2-ws-c)).

## Turn it on

This feature is turned on in code: build with `compliance` (on `mycelium`, which turns on `mycelium-core`'s
`compliance` for the signed-identity surface) and give the node a [`tls`](../reference/configuration.md#tls)
identity, which the records are sealed with.

- [`tls`](../reference/configuration.md#tls): without `[tls]` nothing is sealed.
- [`max_store_entries`](../reference/configuration.md#max_store_entries): leave it `0`. At a live-entry cap the store
  refuses a sealed record's new key; `audit()` then answers an error, a governance change is counted
  `governance_unaudited`, and `audit.chain` reads `not_configured` (#989).
- [`with_audit_sink`](../../src/agent/mod.rs): attach an [`AuditSink`](../../src/agent/audit.rs) before `start()`;
  a sink on a node with no `[tls]` refuses the start by name. With [`persistence`](../reference/configuration.md#persistence)
  as well, each record is written to the node's head journal (`{base_path}/{node}/audit/head.journal`) before the
  sink sees it, which is what keeps one record per `seq` across a restart; a journal that does not read refuses the
  start, and `mycelium doctor` names that refusal in the same words without starting the node (#1074). While the journal cannot be
  written nothing is offered to the sink; once it can, the node resumes by itself and
  [logs which records to export again](../operations/audit.md#6-failure-modes).
- [`audit_checkpoint`](../../src/agent/mod.rs) and [`audit_prune_to_checkpoint`](../../src/agent/mod.rs): the
  retention flow; export before you prune, because pruning is irreversible on the node. A node prunes only to a checkpoint it made itself and remembers.
- [`audit_witness_secs`](../reference/configuration.md#audit_witness_secs): how often this node notes the others' streams; `0` for never.
- [`persistence`](../reference/configuration.md#persistence): what the node saw of each stream is kept in `audit/history.journal` and survives a restart.
- The snippets in [audit § 4](../operations/audit.md#4-export-to-an-external-siem--worm-soc-2-ws-c) and § 5 are not
  run as written; the tests below run the same calls.
- `test_audit_sink_mirrors_sealed_records`, in [`src/agent/http/http_tests.rs`](../../src/agent/http/http_tests.rs):
  sealed records reach the sink in order while the chain still verifies;
  `every_sealed_record_reaches_the_sink_or_is_counted` and `a_seal_the_store_refuses_is_an_error_and_leaves_no_gap`
  beside it: a blocked sink's losses counted, and a capped store's refusal answered, with no gap left in the chain
  unless another seal moved the head in between (`concurrent_refused_seals_leave_a_gap_verification_reports`: then
  verification reports the gap); `a_superseded_seal_still_reaches_the_sink` and
  `a_sink_attached_after_start_counts_what_it_misses`.
- `a_superseded_slot_is_not_reused_after_a_restart` and
  `recovery_treats_every_slot_not_holding_a_record_of_this_node_as_held`, in
  [`src/lib_tests.rs`](../../src/lib_tests.rs): a slot holding anything but the node's record, or a tombstone, is
  held — never sealed at, after a restart either — so the sink never holds two records at one `seq` (#995);
  `a_record_offered_to_the_sink_is_not_resealed_when_the_store_loses_it` and
  `a_seq_is_not_reused_after_its_record_tombstone_and_checkpoint_are_gone` beside them: under `[persistence]` the
  head journal keeps every seq the node offered; `a_superseded_slot_leaves_one_linear_chain_without_a_restart`: the
  export is one chain and the node's stream links across the gap.

## See it work

The [example index](../../examples/README.md#the-capability-matrix) lists
[`auditor_questions`](../../examples/README.md#the-capability-matrix): who did this, can you prove the log was not
edited, and can you erase one person, each answered by running the mechanism. CI runs it.

## What it guarantees, and what it does not

- **Guarantees:** [`audit.chain`](../reference/guarantee-catalogue.md#audit.chain) (rev 2) — governance actions at
  the gateway sealed into the tamper-evident chain, enforced with `[tls]` on a store with no live-entry cap;
  [`audit.sink`](../reference/guarantee-catalogue.md#audit.sink) (rev 3) — sealed records offered to an external sink,
  original bytes kept, every one it did not receive counted (`audit_sink_unmirrored`) and kept in the chain
  ([deprecations §225](../guide/deprecations.md)), and at most one record per `seq`: a slot held by anything but the
  node's record is never sealed at, and is counted on `/stats` as `audit_held_slots`; across a restart, with
  `[persistence]` (§245).
- **Not built:** nothing shows what the maker of an evidence file left out, and a witness's note is a member's word
  ([ledger](../operations/what-is-proven.md#audit-standing-outside-the-fleet)); the chain is per node and proves a record was not edited, not that a node recorded everything it
  did; the newest records can be deleted by any member, and who notices is
  [in the runbook](../operations/audit.md#when-the-newest-records-are-taken-away); a seal that fails does not refuse the action it records (it is warned about, and a governance change counted
  `governance_unaudited`); the sink's mirror copy can be dropped under back-pressure, and nothing re-sends it; without
  `[persistence]` a slot that reads empty after a restart (a write lost, a tombstone swept) can have its `seq` signed
  again (§245); full verification from genesis after pruning is
  offline, against the exported archive ([audit § 5](../operations/audit.md#5-retention--checkpoint-export-prune-soc-2-ws-d)).
- **Evidence:** the ledger row
  [persisted state is repaired before the first acknowledged append](../operations/what-is-proven.md#persisted-state-repaired-before-first-acknowledged),
  which includes the audit chain's head recovered, verified, from the persisted stream at restart; the
  [guarantee-report row](../operations/what-is-proven.md#node-says-which-guarantees-enforces-why) covers how a node
  reports these two.

## Go deeper

- **Guide:** [09, security](../guide/09-security.md#three-questions-an-auditor-asks).
- **Runbook:** [audit](../operations/audit.md) (recording, querying, verifying, export, retention, failure modes).
- **Design:** no design record; the SOC 2 audit-gap work is the record, and the
  [shared-responsibility matrix](../operations/shared-responsibility-matrix.md) says which controls are the
  substrate's and which the operator's.
- **Code:** [`src/agent/audit.rs`](../../src/agent/audit.rs) (records, chain verification, checkpoints, the sink
  trait), [`src/agent/audit_history.rs`](../../src/agent/audit_history.rs) (what a record's standing rests on), [`src/agent/audit_witness.rs`](../../src/agent/audit_witness.rs) (notes), [`src/agent/audit_evidence.rs`](../../src/agent/audit_evidence.rs)
  (the file and its check).
