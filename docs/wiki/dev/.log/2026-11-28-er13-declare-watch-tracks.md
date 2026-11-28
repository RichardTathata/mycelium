## [2026-11-28] ingest | ER13: the declare watch keeps track of what it declared

R10-02, R10-05 and R10-12 (`docs/plans/external-engineering-review-2026-11-26.md` §4, tier 2), with the worse paths the
triage found. `Watch::tick` (`src/declare.rs`) published its skill list only after the whole loop. It replaced the
list before a DELETE whose result it discarded, then marked the tree seen. It classed a 5xx as `Rejected` and
remembered it. It retracted a unit's old handle before declaring the new text. `retract` handled units only.

The durable rules:

- **A watch's record of what it declared changes only on the gateway's confirmation.** A failure keeps the item and
  leaves the tree unseen, so the next tick does the work again.
- **An unanswered write is unknown, not refused.** It is recorded as possibly landed, per the receipts rule.
- **A transient status (5xx, 408, 429) is the gateway's state, not the content's.**
- **Declare before retract, now that ER10 makes the order safe.** This is ER10-F2's queued follow-up, closed.

Limit stated, not closed: a restarted watch has no record of its predecessor. Deleting templates it did not write was
rejected, since an agent promises only its own behaviour and another writer may own the name. A persisted state file
was rejected too, since the tool runs outside every recording and owns no project state.

Pages: none in the wiki. Outside it: `docs/features/declare.md`, `docs/reference/cli-json.md` and the two
`declare-watch-*` goldens (additive fields), `docs/guide/00-concepts.md`, `docs/guide/deprecations.md` §TBD-ER13,
`CHANGELOG.md`.
