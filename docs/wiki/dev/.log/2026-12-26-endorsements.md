# 2026-12-26 — endorsements (signature work, PR 4)

- **A certificate record is a certificate and the CA's endorsement** of the node's Ed25519 and ML-DSA-65 pair
  (`mycelium-core/src/tls/node_record.rs`). `NodeTls::verify_node_record` is the one reader. No endorsement, no anchor, and no place
  under the cap of 16 keys. `deprecations.md` §274.
- **Rank is the first issue** (OID 67762.3.1), dated by the CA's `issued.jsonl`. A certificate made again for an old key ranks where
  the old one did.
- **A fold must not hash its records over and over.** A record grew from 0.35 KB to 5.7 KB, and the fold took the SHA-256 of each kept
  one several times for each certificate, with an unoptimised `sha2`. In a debug build the passes grew long enough that the identity
  watcher, which keeps folding while anyone asks, held its worker, and the compaction it had spawned there never ran
  (`an_often_rotated_peer_does_not_exhaust_the_kept_anchor_budget`: every counter 0, and nothing durable past the 32nd). The digest
  is kept with the certificate, and taken with `ring`.
- **The date of a node's next key** came from any record under its prefix, whoever wrote it; now only from the CA's
  (`own_newest_issuance`). The row in owner-signed-records.md is closed.
