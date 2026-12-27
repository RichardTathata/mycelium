## [2026-12-27] ingest | A bound on work is one recorded wait; a named RNG stream advances (#833, #891)

- **#833:** a wait for work with a bound was a cancellable sleep of a recomputed length. It is `sim_seam::Deadline` now: one length, recorded only when it
  runs out, and a replay reads from the trace who won. Inventory §3.1.7.
- **The review found what the first version's test could not:** work that is slow on the recording's wall takes no time in a replay, so a loop that
  read its state again after the bound had another outcome, silently. A replay test needs a case where the machine was slow.
- **A kernel belongs to its thread**, so a test that installs one on its own thread records every other task there. `under` in
  `call_cancel_tests.rs` runs the subject on a thread and a runtime of its own.
- **#891:** the per-stream draw counter lived on an object built for each read. It is on `Sources`. Both corpora are unchanged: neither draws twice from one stream.
- **How to tell a corpus re-recorded for a reason from one re-recorded to hide a divergence:** the PR names the streams whose entries change and why, and
  the diff of `choices.trace` touches those and no other. A changed line on a stream the PR does not name is a divergence nobody explained.
- **Messages carried one nonce in a recording:** every emitted frame draws from `nonce`, so with the old counter a recorded node's second frame was a repeat to
  its peers. A recording made now can therefore hold more than an old one of the same run. R10-06 (ER33) had built the counter and taken it out; the
  co-op replay it broke passes now.
