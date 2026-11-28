## [2026-11-28] ingest | ER3-F1: an id past 2^53 is refused; a fresh base carries a discriminator

Engineering review ER3-F1 (pre-existing). Every id a replicated or replayed record names now passes `id_after`
(`checked_add`, then the 2^53 limit) before it fences a tuple space or blackboard; `fence_past` refuses a fence past
the limit; a WAL naming one fences at the limit. Before, `u64::MAX` overflowed (`put_with_id`, the WAL replay) or
saturated (`apply_with_id`, the mirror's record fence) and the next local id wrapped to 0. The fresh id base adds a
discriminator below 1 024 through `sim_seam::rng_u64_below`; the decision asked that two primaries started in one
millisecond not collide, and what a 2^53 budget allows is narrower — they start apart and overlap after about 340 ids;
ids that cannot collide would need the discriminator in every id (a stride), which changes ER3's density and its WAL
fence (stated, for the maintainer). Under `sim` the companions keep their last base per kernel
(`sim_seam::kernel_epoch`, new), so a replay in the binary that recorded it decides as the recording did.

Pages: `companions/tuple-space.md` and `companions/blackboard.md` unchanged (they cite the feature pages). Outside the
wiki: `features/tuple-space.md`, `features/blackboard.md`, `what-is-proven.md#fresh-id-space-not-reissued`,
`deprecations.md` §TBD-ER3-F1, `CHANGELOG.md`.
