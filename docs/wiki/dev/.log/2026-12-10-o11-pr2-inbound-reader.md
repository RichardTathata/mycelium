## [2026-12-10] ingest | §9 O11, PR 2: under `flush` the connection reader queues a received record and does not wait for its sync; row I4 closed

`docs/wiki/dev/architecture/runtime-invariants.md` § Persistence: the apply-then-append paragraph says the reader hands
a record to the WAL rather than awaiting it, a new paragraph states what the reader now promises under `flush`, the
cap paragraph no longer lists the quorum-evidence write among the writers not held to the cap, and invariant 6's *not
changed by it* no longer names the reader. Plan: `docs/plans/identity-and-lifecycle.md` rev 0.43, §9 O11 (*PR 2,
closed on evidence*; O11 closed) and row I4 (closed, exit 14 met). Ledger rows `what-is-proven.md#call-soak` and
`#call-cancel-behind-collector`; `deprecations.md` §207; feature pages `persistence.md` and `mandates.md`.

- **The mechanism.** `WalHandle::append_queued` (crate-internal): under `flush` a blocking `send` with no ack; under
  `async`/`os` exactly `append`. `append_inbound` (the `Data`, `SignedData` and anti-entropy arms, through
  `apply_inbound_then_append`) and the quorum-evidence write for other kinds use it. The evidence of a control kind or
  of `rpc.result` keeps B1's M4 path (its `append` spawned off the reader). Nobody read the old ack (`let _ =`), so no
  receipt changes; the writer still syncs every batch holding an append under `flush`, and counts and poisons on a
  failure.
- **Why it was needed after PR 1.** Group commit batches what is queued; a reader awaiting each ack is a serial
  producer with one record queued at a time, so it still paid one sync per record, and every frame behind a burst on
  one connection waited for those syncs.
- **Kept:** apply, then WAL; the inbound window closing at enqueue (replica-sync unchanged); backpressure — a full
  queue holds the reader, nothing dropped.
- **Changed:** a `flush` node may apply and forward frames before the records ahead of them on that connection are on
  its disk, within a bounded lead shared by every reader (half the writer's channel, 20 000 by default), where it was
  one record per connection; a reader at the lead waits for the writer's sync, counted (`inbound_lead_waits`).
- **Found by the enumeration, fixed:** the evidence write appended and gossiped whatever the store answered, so
  evidence refused at the live-entry cap reached the WAL — the sibling of ER43's S1(b) at the reader's other append.
- **Tests,** each seen failing first with main's reader (dc3f3af0) planted back: the reader over a real handler with
  a test standing in for the writer (`WalHandle::from_parts`, now under `test-support`), and two over a writer held
  at its sync (`WalFaults::hold_sync`) — the records share a sync and are on disk after it; the reader is held at a
  bounded lead (512 + 1 of a 1 024 channel), a local `append_try` still finds room, and nothing is dropped (that one shown on a one-thread runtime by yielding, not by sleeping).
- **Evidence for I4's exit 14** (release, Apple M2 Max, one run each, other builds running): the 10⁵ soak under
  `flush` on this tree with the bounded lead, 32 min 45 s, bound 1 at 4 ms p50 / 16 ms max (the lead, 2 000 000 at the
  soak's threshold, never reached); under the default, 27 min 55 s,
  bound 1 at 4 ms p50 / 16 ms max (2026-12-10); every forward `stopped` and nothing dropped in both; the 10³ shape under
  `flush`, `async` and no `[persistence]` passing; the row's three `#[ignore]`d measurements re-run and passing.
- **Still open:** the journals (O12); `PEER_WRITE_STALL_DEFAULT_MS` to re-measure; best-effort signals behind the
  gateway's own flood (O13, A1).
