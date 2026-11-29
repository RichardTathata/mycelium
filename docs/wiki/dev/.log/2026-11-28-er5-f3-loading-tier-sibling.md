## [2026-11-28] ingest | ER5-F3: a stopped loading tier does not mask a live sibling's

Every install in a namespace advertises one key, `cap/{node}/{ns}/loading`, so a stopped tier's late tombstone could
mask a sibling's step (`docs/plans/engineering-review-urgent-fixes.md`, ER5-F3). ER10's per-registration withdrawal
(a registration's withdrawal writes nothing over a newer one) closed it; the test that says so,
`a_stopped_loading_tier_does_not_mask_a_live_siblings` (two names in one namespace, then a withdraw-then-re-reserve of
one artifact), passes on the base — a pin, not a fail-first. The progress callback now registers the new step before
it drops the previous one (`Option::replace`), so even the tier's own step change has no window in which its old
registration is the newest; the stale comment ("tombstone the previous step first") went with it.

Pages: `concurrency/lock-order.md` row 22. Outside the wiki: `docs/features/stem.md`.
