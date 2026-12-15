## [2026-12-15] ingest | A held revoke write needs no disk under it (PR #1000's CI flake)

`a_call_that_completes_while_its_cancel_is_recorded_is_answered_completed_and_its_result_kept` timed out on PR #1000's
CI (no Rust in the branch) waiting 15 s for `tasks/cancel` after its held revoke write was released. Root cause: a
stalled CI disk under the gateway's WAL `fdatasync`, the only wait left after the release; the four tests in flight
reported together after 18 s of silence, and the failure's report waited for the runtime's drop, which waits for the
blocking sync. No product hang: the cancel's durable write has no bound by design (`CallSink::decided`'s doc).

- **Rule (new):** a test that holds the revoke write to order a cancel's answer and bounds the released answer runs its
  gateway without `[persistence]`, unless the write's durability is its subject. Nine tests in
  `src/agent/call_cancel_tests.rs` changed; the module doc says so.
- **Fail-first:** a 16 s sleep planted in `finish_revoke` when a WAL is attached failed all nine; with the fix they pass
  under it.
- **Still exposed, by subject:** the *answered once on disk* tests keep the WAL and its bounds.

Pages: `dev/testing/testing.md` (*A held write needs no disk under it*); `docs/plans/post-360-hardening.md` §3.6.
