## [2026-12-27] ingest | Contending proposers let one of them by, and a spent proposal reads the slot (#877, #882)

Contending proposers pre-empted one another through all three ballots in a fraction of a second, with no message lost, and
answered `Timeout` without looking whether the slot had been decided meanwhile, for their own value too.

- **A proposer that loses a ballot stands back** before it draws the next (`ConsensusEngine::stand_back`), while a rival is
  ahead and no decision is seen, at most 500 ms (`STAND_BACK_MAX`). It changes only when a ballot is drawn. Ahead is: this
  node's own acceptor is promised to the rival, or has not yet heard the ballot that refused this one, or the rival's
  prepare was heard at a higher `(ballot, node)`. The last part is what makes it work: proposers that start together draw
  the same ballot, each one's own acceptor is then promised to itself, and by the promise alone nobody stands back.
- **A proposal with no ballot left reads the slot before it answers** (`ConsensusEngine::settle`, for `propose_receipt` and
  `cross_propose`; not for a carry), and waits for the decision when its last ballot was refused, up to `phase1_timeout`.
  Waiting after a refusal during the vote, too, extends the decision of 2026-12-22, by the maintainer, 2026-12-26.
- **`ConsensusConfig::rival_wait`** bounds both waits, from the call. A single try for a lock has 1 s, a seat claim none.
- **Its own proposal, committed by a rival, is `Committed`**: the slot's live top is this proposal's envelope, token and
  window included, and this node's own acceptor accepted it during the proposal (#1116's rule, now the engine's). The same
  value in any other envelope is `AlreadyDecided`: a renewal keeps its decision's identity, so the identity is not enough.
- **`LockService::lock` tries again after a contended `Timeout`**, with one value for all its tries, so a decision that
  lands for an earlier try is renewed and not waited out as a stranger's lease.
- **Found on the way:** a refusal inside the loop compared the live decision with the value the proposal carried by then. A
  proposer that had adopted a rival's value was told `AlreadyDecided`, "decided for your value", when the rival won.
- **The review of #1199 found four faults in this, all fixed fail-first.** (1) A lock's guard counted its deadline from the
  try that committed; a later try can commit an earlier one's envelope, so the guard outlived the lease by 11 s and a second
  node held the lock. Every guard is now made by `Acquiring` (`src/agent/consensus_handle.rs`), whose deadline is that of the
  decided envelope, and `lock` renews a short one. (2) A leader whose renewal was not decided found its own earlier term
  and was told `AlreadyDecided`, so `Ok`: a decision that stood before the proposal began is no answer to it
  (`Ending::stood`). (3) An old policy called again replaced a newer one. (4) An acquire that gave up could leave its own
  lock held by nobody. The model now has the tries of one lock call and the read after each (`SlotModel::two_tries`).
- **A member could be told `Superseded` and not who leads.** Another member's acceptor says that the slot is decided before the
  decision's record has arrived; `elect_leader` and its route read the slot at once. Both wait up to 1 s for it now. Found
  because one of a dozen measuring runs ended without its figures: its output had been thrown away. Older than this work.
- **#1125** (a seat claim whose own attempt a rival committed) and **#1127** (a policy decided after a `Timeout`) **stay
  open.** The first form of this work closed them on the evidence of the slot's record, which carries no votes and which any
  member can write. What confers authority now takes only votes this node counted (`ConsensusConfig::counted_here`).

**Measured on a shared, loaded machine.** 120 elections by every member at once, rounds with no leader:

| | 3 members | 5 members |
|---|---|---|
| before | 42 | 70 |
| the slot read, no stand-back | 44 | 61 |
| standing back by the promise alone | 8 | 11 |
| and ordered by the prepares heard (built), of **480** | 1 | 9 |

**Overloaded it is less good:** with eight meshes of five at once and six busy loops, a load of 65, 153 of 1600 rounds had no leader.
No round of these, nor of 1,500 without load, had two leaders or two decisions, each member's answer and record compared.

In the built version a `Timeout` came only in rounds nobody won; before, some member was told one in every round. A call
took 0.2 to 0.3 s at the median with three members and 0.3 to 0.4 s with five; at p95 0.7 s, and 0.9 to 5 s. **With every acceptor promised to a rival that died**, all calling
at once, 60 rounds: no leader in 1 and 8, where 20 rounds had 6 and 11; 0.74 and 0.79 s at the median. A `try_lock` that
three and five nodes make at once, 60 rounds: nobody held it in 0 and 5, where it was 24 and 38. A free lock nobody else
wants (0.17 s) and a held one (about 1 ms) cost what they did.

#882's own test, two nodes and one lock: 0 failures in 640 loaded runs, where it was 6 in 640.

**No message was added:** a proposer reads the prepares it is sent anyway, so wire 13 and its digest are unchanged.

**With the bounded local waits (#1152):** a rival's decision reaches the others after its own log has answered for the
slot's first record, or after `wal_ack_timeout_ms` (5 s). That is as long as `phase1_timeout`, the most a spent proposal
waits, so beside a rival whose disk has stalled a caller can still be told `Timeout` for a slot that is then decided; its
retry reads the decision. For its own decision, committed by a rival, a node's receipt says what `commit_decision` says:
`Unknown` when its log did not answer, after one bound for all the records.

**Not built:** a bound that adapts to the fleet; more ballots. Pages: `acceptor-model.md`,
`docs/features/consensus-electorates.md`, guide 04, `docs/operations/diagnostics.md`, `docs/operations/what-is-proven.md`,
`docs/plans/post-360-hardening.md` §3.6.
