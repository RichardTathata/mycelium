## [2026-12-26] ingest | a fleet's id, the 3.0 CA marker and key files, and no key without a certificate

- `deprecations.md` §268; page: [security](../security.md), the new section on the fleet, its marker and its keys.
- **`caGeneration` alone could not tell a 3.0 CA from a 2.x one**: a first CA carries no extension. The marker
  (`1.3.6.1.4.1.67762.2.2`) does, and holds the fleet's id and the CA's ML-DSA-65 key.
- **The fleet id of the pinned fixture was computed a second time with OpenSSL alone** from the two seeds: the same 64 digits.
- **Closing the legacy class under a first CA broke first contact.** Peers had learned each other's key from the TLS handshake; the
  certificate record came with the first state sync, up to a health interval later. A node now hands its record over on each
  connection. Fourteen of 2,400 library tests failed; ten of them were this one cause.
- **rcgen writes a 2 KB extension**; the CA certificate is 2.3 KB and is never sent in a handshake.
- **A refusal at the handshake is named by the dialling side**: in TLS 1.3 the client checks the server first, so the listener never
  sees the other fleet's certificate.
- **The review's round, same day.** A node with only the fleet's `ca-cert.pem` made a CA over it; one given another node's
  certificate ran and nobody believed it. `check_identity_files` now refuses everything `load_or_generate` would, so `doctor` and
  `start()` agree, and one test compares the directories before and after seventeen refusals.
- **"Not judged yet" had been read as "revoked"** in three places: the `SignedData` arm, the sealed-record exemption and
  `member_keys_of`. All ask `CoreCtx::is_key_revoked` now.
- **A hand-over test that passed without the hand-over**: a node's own record is the first frame it sends, so in a plain pair it
  arrives by itself. The test starts the sender first, so that frame is lost.
- **First contact lost writes for 30 s.** CI's `a_signed_gossip_record_above_a_live_record_names_its_copier` failed in three full
  runs at 20 s. Reproduced with the judging held: the frame arrived, was refused, its nonce stayed marked, and the write landed
  after 30.0 s, one pull window (`health_check_interval_secs` × `peer_eviction_intervals`). Trust itself came at once. The old
  hand-over put the record behind the frames that caused the dial, and nothing judged it before the next frame.
- **A plant that blocks a tokio worker starves the tasks queued on it**: use `block_in_place`, or the test times itself.
