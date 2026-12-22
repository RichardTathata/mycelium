## [2026-12-22] ingest | Restart revocation tests read a single-shot control (#1084)

`lib_tests::a_revocation_still_filters_after_the_verifier_restarts` failed at `assert!(a_reaches && after, …)` during a
loaded local `make check`; the assertion's message was lost, so which of the two was false is not known.

- **Cause:** after B restarts, A's writer to B holds the connection the restart broke. Its first write into it can
  vanish uncounted, and what it takes while it backs off is dropped (O2, #746). The test sent the forgery and the
  `after` control behind it once each (`send_signed_as`, `send_direct`, both try-sends), so one lost copy failed it, and
  a lost forgery left `!landed` read over a frame B never saw.
- **Siblings, same file:** `a_fork_from_a_revoked_key_is_not_trusted_after_the_verifier_restarts` (the same
  single-shot `after`, and its ordering receipt needed the forgery and the control to share a route, which a frame for
  all and a frame for one peer do not); `a_revocation_hidden_while_the_verifier_was_down_still_counts` (a single-shot
  forgery and a 500 ms settle: a vacuous pass, not a flake).
- **Fix:** `forgery_reaches` re-sends the forgery until its own nonce is in B's seen-set (`ShardedSeen::contains`,
  behind `test-support`). The `SignedData` arm marks the nonce before it checks the signature and then checks and
  applies the frame without yielding, so B's verdict on that copy is in its store and counters when the receipt reads
  true; the 300 ms and 500 ms settles are gone, and so are the controls and their helpers.
- **Fail-first:** B's frame filter dropping the first copy of the control failed the old revocation and fork tests at
  `a_reaches && after` (#1084's line); dropping the forgery's failed the old revocation test at `received` and let the
  old fork and hidden tests pass over a forgery B never read. The new tests passed with the first copy dropped and
  failed at `received` with every copy dropped (A counted one frame of unknown fate in each run). With
  B's revoked keys planted back into its verifying set, all three new tests fail at `!landed`.
- **Review round 1:** the hidden test now reads `kv_revoked_key_refused` after the receipt (with the count planted
  off it had passed; now it fails); `forgery_reaches` asserts a current-thread runtime, on which its receipt rests; the
  revocation test shows C's writes landing after the refusal too. Two live tests of the same shape were converted:
  `a_kv_write_signed_by_a_revoked_key_is_refused_once_the_revocation_is_seen` and `a_tls_only_node_honours_a_revocation`
  (each passed with every copy of its forgery dropped; now each fails at the receipt, at `!landed` with the revoked key
  re-admitted, and at the count with it planted off).
- **Same shape, not changed (#1117):** the poison tests and the `forge_unsigned_as` sites; with no broken writer they
  do not flake, but a lost copy would pass them. `src/faults.rs`'s revoke probe has the same shape.

Pages: `dev/testing/testing.md` (§ Structural polling, *After a restart, a negative assertion waits on the frame's own
receipt*).
