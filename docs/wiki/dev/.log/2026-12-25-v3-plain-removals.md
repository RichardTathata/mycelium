## [2026-12-25] ingest | 3.0: the plain deprecated items are removed

What 2.x marked `#[deprecated]` and nothing security-bearing reads is gone (`deprecations.md` §260). With
`set_with_min_acks` went core's `QuorumObserver` hook, so `apply_and_notify` no longer looks up a tracker on every applied
update; `hooks.md`, `layers-and-crates.md` and `runtime-invariants.md` say so. Left to their own PRs: the legacy
signature and digest forms, the gateway caller profile, the consensus vote switch and `persisted`, and
`#[non_exhaustive]` on the remaining configuration structs.
