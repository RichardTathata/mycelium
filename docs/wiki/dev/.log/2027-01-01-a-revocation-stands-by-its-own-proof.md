## [2027-01-01] ingest | a revocation stands by its own proof, and a write is marked as seen only when proven

- **Found in a flaky test.** Sixteen rotations at 100 ms on a slow machine: a peer held the node's older keys, had not read the newest certificate, and dropped what came under the
  new key, the `retired` record among it. The drop was marked as seen, so a copy by another path was dropped too. Only a state pull brought it back.
- **Every record written right after a change-over** goes out under the new key: `retired` and `stolen`, the key history signed again (`sys/identity-proof`,
  `sys/identity-signed`), the role claim, the audit's linking record, and whatever the application writes. The first two prove themselves and carry the new certificate, so once one
  is taken the key is trusted for the rest. **Still late:** one of the others that overtakes the revocation (each key has its own shard), until it comes again or with a pull.
- **The reader** (`connection.rs`, `SignedData` arm): a trusted key, else a judging in progress is waited for (at most 200 ms, one frame), else `revocation_proves_itself`. The frame says nothing
  then of who sent it or when, so it is no sign of life.
- **Two name spaces in one seen-set** (`ShardedSeen::mark_proven`): a nonce is read by whoever passes the frame on. A proven write is kept under a hash only this process can work out. So no
  other frame, a signal or an unsigned write, can be there first. Places that mark before they judge (`grep -n "mark_and_check\|mark_signal\|mark_proven" mycelium-core/src/*.rs`): every signal, a
  call refused for another process, a `Data` frame at a node without `[tls]`. None of them has a signature to check.
- **A test's receipt** (`seen.contains(nonce)`) is noted for writes in test builds only, and decides nothing.
- Pages: `docs/operations/cert-rotation.md`, `docs/design/revocation-authority.md` §7, `docs/threat-model.md`, `docs/features/node-identity.md`.
