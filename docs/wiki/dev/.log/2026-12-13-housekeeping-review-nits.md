## [2026-12-13] ingest | Review nits left by earlier PRs, documented

One docs-only PR (`housekeeping-docs`) for the wording nits that reviews of #955, #963, #966 (§212) and #973 left, and
the far-future stamp sentence the owner-signed inventory lacked.

- **`dev/owner-signed-records.md`** — a fourth transport fact: an anti-entropy entry, a live `Data` and a live
  `SignedData` frame each clamp the receiver's clock and store the entry at its own stamp
  (`mycelium-core/src/connection.rs`, the three `hlc.observe_reporting` calls), so one far-future write to
  `cap/{victim}/…` out-stamps every refresh: with an ordinary `refresh_interval_ms` it fails `CapEntry::is_fresh` and
  de-advertises the victim until the wall clock passes it; with a huge one (`3 ×` saturates) it reads fresh for good,
  the forger's content under the victim's key (#977's review). Detected in part (`kv_future_stamps`, CR13 step 1; not
  with the bound at 0, inside the bound, or at replay), not prevented (CR13 step 2 not buildable). The `cap/` row cites it. A signature
  does not answer it: a reader that refuses a forged body still reads the key as absent.
- **`dev/testing/testing.md`** — #973's paragraph now says the test drains both queues and reads only the
  subscriber's fill as a value; the shard's is 0 by the drain (#973's review, N2; #977's review).
- Outside the wiki: `docs/guide/deprecations.md` (table rows §213, §214, §217; §206, §209, §212 wording),
  `RELEASING.md` § 2 (the release check's exemption for a forbidden published feature, as wide as it is), `CHANGELOG.md`.
