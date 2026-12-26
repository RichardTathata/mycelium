## [2026-12-25] ingest | a commit's `persisted` is removed; the receipt is its only durability answer (3.0.0)

- `ConsensusResult::Committed` carries no durability. The engine builds a `CommitReceipt` where it writes the records
  (`commit_decision`) and passes `Proposed = Result<CommitReceipt, ConsensusResult>` up; a verb that answers
  `ConsensusResult` drops it (`outcome`). Before, the receipt was worked back out of the bool and the configuration.
- **That reconstruction had a hole:** no WAL open made `persist_sync` answer `true`, and the configuration then named it
  `OnDisk`. It is `Failed` now.
- `cross_group_propose` had reported `persisted` and had no receipt verb: `cross_group_propose_receipt`.
- **How to fail a commit's write in a test:** hold the voter (`hold_proposals`), wait until it holds the proposal (the
  proposer's own acceptance is then on disk), `poison_for_test` the proposer's WAL, release. Poisoned any earlier, the
  proposer's own promise is `unrecorded` and nothing commits.
- In Python a dataclass without `__bool__` is always true, so removing `persisted` alone would have made
  `if result:` read a failed write as success; it raises.
- Pages: `contracts.md`, `runtime-invariants.md`, `docs/design/contracts-receipts.md` (§1, §5, §7, §8).
