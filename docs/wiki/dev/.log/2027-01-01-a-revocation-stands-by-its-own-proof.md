## [2027-01-01] ingest | a revocation stands by its own proof, and a write is marked as seen only when proven

- **Found in a flaky test.** Sixteen rotations at 100 ms on a slow machine: a peer held the node's older keys, had not read the newest certificate, and dropped what came under the
  new key, the `retired` record among it. The drop was marked as seen, so a copy by another path was dropped too. Only a state pull brought it back.
- **Every record written right after a change-over** goes out under the new key: `retired` and `stolen`, the key history signed again (`sys/identity-proof`,
  `sys/identity-signed`), the role claim, the audit's linking record, and whatever the application writes. The first two prove themselves and carry the new certificate, so once one
  is taken the key is trusted for the rest. **Still late:** one of the others that overtakes the revocation (each key has its own shard), until it comes again or with a pull.
- **The reader** (`connection.rs`, `SignedData` arm): a trusted key, else a judging in progress is waited for (at most 200 ms, one frame), else `revocation_proves_itself`. The frame says nothing
  then of who sent it or when, so it is no sign of life.
- **A write is known again by its signature, not by its nonce** (`ShardedSeen::signed_entry`). A nonce is read by whoever passes the frame on, and a member can send a good frame of
  its own under it: the first cut kept proven writes by nonce alone under a hash nobody else can work out, which did not help, since the node works it out itself for every frame it
  takes. A record taken by its own proof is known by all it says (`record_entry`), and never marks the frame's signature, which may be copied from another frame.
  **Not covered:** the time to live is not signed, so whoever passes a write on can spend its hops. It arrives, and goes no further from there until a pull.
- **Places that mark before they judge** (`grep -n "mark_and_check\|mark_signal" mycelium-core/src/*.rs`): every signal, a call refused for another process, a `Data` frame at a node without
  `[tls]`. None of them has a signature to check.
- **A test's receipt** (`seen.contains(nonce)`) is noted for writes in test builds only, and decides nothing.
- Pages: `docs/operations/cert-rotation.md`, `docs/design/revocation-authority.md` §7, `docs/threat-model.md`, `docs/features/node-identity.md`.
