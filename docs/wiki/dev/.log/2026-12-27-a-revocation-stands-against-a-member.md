## [2026-12-27] ingest | a grant's revocation stands against what a member writes

- **#1167.** A member prevented a revocation with an unsigned record, and undid a signed one by writing the grant's first checkpoint back: last writer
  wins, whoever it is. Now the revocation has a key of its own, `grant/…/revoked`, where **anything refuses**, and the issuing node
  writes it again while the grant stands (`src/agent/grant_revocations.rs`).
- **Give a denial a key where every write means the denial.** On a shared key a signature only proves what was said, not that it is still the last word.
- **"Never written" is the one state a member cannot restore, but a deletion comes close**: the digest of anti-entropy covers live entries
  only, so a node that was away is not told of one, and the store drops it after 3,000 s. So the owner writes its record again, and the
  reader keeps a deletion in its own journal.
- **A synced write takes its stamp before it waits for the disk**, so a member that writes meanwhile wins and the receipt says `Superseded`.
  Four grant routes answered that as written. Read back what you claim.
- **What a member can cause must not stop work under way**, only what the owner signed.
- **A deletion always fits.** A store at its cap refuses a new value and takes a deletion, so a key where every write means the denial can be written on a
  full node too.
- **Act, then journal, in tasks apart.** The loop that remembered deletions, one synced write each, stood before the feed that stops running
  work: 8,000 deletions at made-up keys let a revoked call run to its end. No other loop has that order (`call:` checkpoints, identity,
  client certificates).
- **A bound in numbers is no bound in bytes** (200 deletions at 100 KB keys made 120 MB), and a record signed again keeps its first time, or its hour begins
  anew each time its maker takes it up.
- **Left:** the cases on the [ledger](../../../operations/what-is-proven.md#grant-revocation-hidden), and the grant's own record (#1219).
- Pages: `docs/features/grants.md`, `docs/guide/deprecations.md` §295, `docs/wiki/dev/owner-signed-records.md`.
