## [2026-12-04] ingest | I7-S, PR 2: the addressed node remembers the answers it gave; a node that cannot remember fences its start

The replay half of #813's review, F1: "a replay finds the request already answered" rested on `grant/…/issued`,
`…/refused` and `…/revoked`, KV records any member can tombstone, so the same signed decision — any decider's, service
or consent — was admitted again while fresh. The addressed node now keeps its own record of its answers
(`src/agent/grant_spent.rs`, `SpentDecisions`): a journal under `[persistence]` (`grants/decisions.journal`, never
gossiped) appended and fsynced **before** the answer's KV record, folded at start, held for the latest of the
signature's admission span, the request's window and the grant's `valid_until` (at most an hour), pruned and compacted
when it doubles; an answer whose KV write fails is withdrawn so the retry is admitted. Where it cannot remember (no
journal, or an entry that did not decode) a **start fence** refuses every signed decision an earlier process could have
admitted: `t < start + max_clock_drift_ms` (the drift bound ahead), `409 decision_predates_start`. An issue reads
`…/checkpoint` only as this node's signature for that request's scope (#819's review: a forged `seq` blocked it).
`CONSENT_DECISION_DOES_NOT_NAME_WHAT_WAS_SHOWN` is `false`.

The durable rules: **a node's answer to a request rests on a record it alone writes, read before the KV; the KV copy is
for the other readers.** And **a memory that a restart can lose is paired with a fence over everything the lost memory
could have admitted** — here the signature's admission span from the start, so the cost is stated (up to the drift bound
of refused signed decisions after each start, without `[persistence]`).

Pages: `dev/owner-signed-records.md` (the `grant/…/issued` row: the replay closed, the checkpoint read verified),
`dev/security.md` (#813's rules: closed), `dev/concurrency/lock-order.md` (row 85, `SpentDecisions::held`). Outside the
wiki: `docs/features/grants.md`, `docs/features/consent-certificates.md`, `docs/operations/what-is-proven.md`,
`deprecations.md` §186 (§185 held by #885), `CHANGELOG.md` (with the released-versions note), `RELEASING.md`,
`scripts/check-release-blockers.sh`, plan row I7-S and §8.

**Review round 1 (#886)** sharpened three rules. *A memory that did not exist before this start remembers nothing* —
"no file" is not "nothing answered" when the WAL survived (the reviewer's probe: journal deleted, WAL kept, the replay
admitted). *A withdrawal is journaled only when the write cannot have reached the disk* — `DurabilityNotEstablished`
never means absent, so forgetting it on disk let a restored answer be replayed. *A memory of answers never blocks a
revocation* — revocations and refusals are not fenced, a revocation the KV lost is re-stated, and the journal write
follows the offer and the sweep (the coordinator's D-b: the node's memory promise is about its own answers and does
not bear on its revocation promise). Every bound is capped at an hour; `mark_started` runs on every start (the replay
corpus re-recorded) and an unmarked memory fails closed.
