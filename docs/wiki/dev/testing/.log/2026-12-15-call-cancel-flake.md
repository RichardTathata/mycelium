## [2026-12-15] ingest | A held revoke write needs no disk under it (PR #1000's CI flake)

`a_call_that_completes_while_its_cancel_is_recorded_is_answered_completed_and_its_result_kept` timed out on PR #1000's
CI (no Rust in the branch) waiting 15 s for `tasks/cancel` after its held revoke write was released. After the release
the only wait left is the gateway's WAL `fdatasync`. The evidence (four tests in flight reporting together after 18 s
of silence; the failure's report waiting for the runtime's drop, which waits for the blocking sync) is consistent with
a stalled CI disk; a VM freeze would look the same, and the fix is harmless there. No product hang: the cancel's
durable write has no bound by design (`CallSink::decided`'s doc).

- **Rule (new):** a test that holds the revoke write to order a cancel's answer and bounds the released answer runs its
  gateway without `[persistence]` and without an evidence journal. Its "on disk" assertions read the gate
  (`before_revoke_write`), not the disk. Ten tests in `src/agent/call_cancel_tests.rs` changed, the every-door test
  among them (#1006's review); the module doc says so.
- **Fail-first:** a 16 s sleep planted in `finish_revoke` when a WAL is attached failed all ten; with the fix they pass
  under it.
- **Kept on the WAL:** the two `…_while_the_revoke_write_is_held` modes (their `mode` is the WAL's; 30 s bound, passed
  under the plant), and the crash test — which aborts the cancel at the gate, before the write, so it pins only that a
  crash before the write leaves no record. Persist-before-apply for a required-sync write is pinned in core
  (`a_refused_required_sync_write_leaves_nothing_visible`, the `hold_after_sync_under` test in `src/lib_tests.rs`);
  **no test pins it for the revoke write itself.**
- **Harness:** `call_mint_tests`' node and CA directories are named by process id as well as port (`test_dir`): another
  test process drawing the same port could remove a live directory.

Pages: `dev/testing/testing.md` (*A held write needs no disk under it*); `docs/plans/post-360-hardening.md` §3.6.
