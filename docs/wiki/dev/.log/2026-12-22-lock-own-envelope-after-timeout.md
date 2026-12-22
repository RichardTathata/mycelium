## [2026-12-22] ingest | a lock acquire whose own envelope a rival committed is granted

**What (#1116):** `distributed_lock` and `POST /gateway/overlay/lock/acquire` mapped `Timeout` to an error (and
`Superseded` / `AlreadyDecided` to `Superseded`) without reading the slot. A rival's phase 1 could adopt this node's
accepted envelope after this node's ballots were spent and commit it, so the slot named this node and this acquire's
nonce while the caller was told it failed — the lock held by nobody for its TTL. Both doors now go through
`lock_guard_after_refusal` (`src/agent/consensus_handle.rs`). The engine is unchanged (#877/#882). Pages touched:
`architecture/runtime-invariants.md` (Distributed locks), `owner-signed-records.md` (the `consensus/life/` row).

**Durable knowledge:**
- **A proposal's result is not the slot's decision.** `Timeout` and `Superseded` say what this proposer's ballots did,
  not whose value was decided; a door that issues a releasable handle reads the slot on those results too.
- **Ownership is the per-call value, not the proposer.** The envelope keeps the original proposer through adoption, so
  "proposer is this node" alone would take an earlier acquire's lease; the `{holder}:{nonce}` value is the test.
- **A deterministic adoption interleaving:** hold the rival's listener on the slot (`hold_proposals`), wait until the
  proposer's proposal reached the hold (it has accepted its envelope), refuse its later claims unmade
  (`TEST_REFUSE_OWN_CLAIMS`), let the rival propose (it adopts and is told `Superseded`), then release the hold. The
  proposer ends `Timeout { ballots_tried: 3 }` in well under a second. Shared as
  `lock_lifecycle_api_tests::rival_commits_own_envelope`.
- **An unsigned record plus a broadcast value is not evidence** (review round 1): the `{holder}:{nonce}` value and the
  envelope's token travel inline in the proposal, so the refusal path grants only after this node's own acceptor
  accepted this acquire's envelope (`OwnClaimWatch`), and the residual — a byte-identical forged record — is listed on
  the owner-signed-records page.
