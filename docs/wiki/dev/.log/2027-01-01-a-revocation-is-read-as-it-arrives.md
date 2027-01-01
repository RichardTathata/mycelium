## [2027-01-01] ingest | a revocation is read as it arrives, not as the store holds it later

- **A watch says that a key changed; its reader finds what stands there by then.** A member that wrote over a revocation every 0.2 ms left the provider nothing to read:
  work under a revoked grant went on for as long as it wrote.
- **`mycelium-core/src/arrivals.rs`**: an observer registers a prefix, a cheap test of the key and the value, a largest value and a queue, and is handed each write as it reaches the
  store, whether it wins, loses or finds no room. An observation, no rule: what is applied is the same with and without one. Nothing waits for it; what finds the
  queue full is counted.
- **Users:** grants' revocations and calls' cancels (`grant_revocations::read_on_arrival`).
- **Verify what arrives.** It is what somebody wrote; the authority checks the signature, as it did for the store's copy.
- Pages: `docs/features/grants.md`, `docs/guide/deprecations.md` §295.
