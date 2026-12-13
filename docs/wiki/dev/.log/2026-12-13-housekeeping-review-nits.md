## [2026-12-13] ingest | Review nits left by earlier PRs, documented

One docs-only PR (`housekeeping-docs`) for the wording nits that reviews of #955, #963, #966 (§212) and #973 left, and
the far-future stamp sentence the owner-signed inventory lacked.

- **`dev/owner-signed-records.md`** — a fourth transport fact: an anti-entropy entry, a live `Data` and a live
  `SignedData` frame each clamp the receiver's clock and store the entry at its own stamp
  (`mycelium-core/src/connection.rs`, the three `hlc.observe_reporting` calls), so one far-future write to
  `cap/{victim}/…` fails `CapEntry::is_fresh` and out-stamps every refresh until the wall clock passes it. Detected
  (`kv_future_stamps`, CR13 step 1), not prevented (CR13 step 2 not buildable). The `cap/` row cites it. A signature
  does not answer it: a reader that refuses a forged body still reads the key as absent.
- **`dev/testing/testing.md`** — #973's paragraph now says its assertion covers the handler half of `combined` only;
  the shard half is 0 by the drain (#973's review, N2).
- Outside the wiki: `docs/guide/deprecations.md` (table rows §213, §214, §217; §206, §209, §212 wording),
  `RELEASING.md` § 2 (the release check's exemption for a forbidden published feature, as wide as it is), `CHANGELOG.md`.
