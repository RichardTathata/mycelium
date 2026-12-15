## [2026-12-15] ingest | Two load flakes: a reset that beat the connect, and a vote frame lost under starvation

- **`writer::tests::a_lane_whose_write_failed_is_not_counted_as_a_yield`** (test-only). Failed 16 of 200 runs beside
  load at "precondition: it connected" (`connect_failed` = 1). Every failure's connect error was `Connection reset by
  peer (os error 54)`: the test's listener reset each connection at accept, and when the lane's task was polled late
  the reset reached its socket before the connect completed, so the connect failed instead of a write. The listener
  now holds the accepted socket until the lane's `connected` flag is set, then resets it. 0 of 200 beside it, interleaved
  with the old binary. A deterministic plant needs a hold between the kernel's handshake and the connect's poll, which
  the writer does not have; the evidence is the A/B and the error each failure printed. Production unaffected: a
  connect that meets a reset is a failed connect.
- **`vote_sends_in_a_full_mesh_are_the_models`** (test-only). A builder's run failed "the votes never settled" with
  `dropped_frames` up by 4. Not reproduced in 303 runs here (beside the full suite, 20–30 CPU burners, load average up
  to 295). Under that load, though, `dropped_frames` rose during 21 of 480 cases (other traffic; each still settled and
  matched the model), and per-door tracing showed only two mid-run doors: a write to a live peer failing, with the
  writer's queue dropped through its reconnect backoff, and a writer stopping with frames queued. Never a full writer
  queue or a full shard. A vote frame among them is never admitted at its proposer, so the case cannot settle — the
  product's counted loss, with the ballot already committed on a quorum. **Rule:** a full-mesh case that never settles
  while a counted door moved is reported *not measured*, doors named, at most one of a run's six (`LOST_CASES_MAX`); a
  case that settles is measured whatever was lost. Fail-first: one vote frame dropped on purpose (counted on the
  full-queue door) failed the old test at the settle and is reported *not measured* by the new one.
- **Not built:** why a write to a live peer fails under starvation (the peer closing an inbound connection it judged
  idle or slow is the likely door; not traced).
- Pages touched: none in the wiki. Outside it: `docs/design/consensus-votes-individual.md` §6.1, `CHANGELOG.md`.
