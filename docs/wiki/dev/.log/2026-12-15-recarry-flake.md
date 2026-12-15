## [2026-12-15] ingest | a carry its own acceptor refuses, in both interleavings

CI flake on PR #1006: `with_the_group_unrecorded_a_recarry_cannot_complete_…` returned
`Complete { slots: 1, conflicts: 1 }` where it pinned *not decided*. Root cause: the carrier's own listener refuses the
carry proposal (a live record of v0), and the shared member's vote can be read before that refusal. Then the carrier's
claim and that vote are a quorum, `try_commit_if_ready` refuses the commit at the live record (`Superseded`), and the
carry counts a conflict and completes. This is safe: no record is written, the read stays v0, and the acceptor state
is the one the default already leaves. The sibling (a carrier holding the predecessor's record) has the same race and
completed with `conflicts: 0`, a detection gap. It is fixed in `carry_slot` (§228): a `Superseded` carry whose own
acceptor holds another value above the record counts a conflict. Both tests now assert the safety and the allowed
results, and four tests force each order (`hold_proposals` for vote first, a vote filter for refusal first). Updated: [testing](../testing/testing.md) (the proposer's own refusal is not ordered
before a remote vote); design note §8.5, `what-is-proven.md` and `deprecations.md` §107 corrected.
