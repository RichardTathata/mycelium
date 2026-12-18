## [2026-12-17] ingest | A later copy with more hops than the first is counted (RG5 step 1)

The signal reader relays only a frame's first copy; every later copy of the nonce is dropped at the seen-set, before
admission and the forward. #1008's full mesh showed the cost: a member first reached at TTL 1 relayed to no one and
dropped the origin's direct copy, which had budget left. `relays_hops_spent` could not tell that from a budget whose
later copies were spent too. Now counted, detection only (no forward, admission or dedup change):

- `ShardedSeen`'s entry is a `SeenEntry { ts, first_budget, counted }` (8 → 16 bytes: about 8 B × `max_seen_entries` more (that setting is auto-scaled to max(100 000, N × 1000) or set by the operator: ≥ 0.8 MB, about 8 MB at N = 1000), a soft bound enforced at the GC tick, not on insert, as the set's own is).
  `mark_signal` records the first copy's clamped budget and, in one `compute` whose closure reads only its input,
  raises `counted` the first time a later copy beats it — so racing copies count a message once. The budget lives in
  the entry, so the GC tick and the emergency trim evict it with the nonce; there is no second map to keep in step.
- `mark_and_check` (local emits, `Data` frames) records no budget, so an emit's echo is never counted; a frame
  addressed to this node records none either (its route ends here, #162).
- `SignalHandlers::later_copies_more_hops` / `later_copies_more_hops_spent_first`; `/stats`
  `signal_later_copies_more_hops`, `signal_later_copies_more_hops_spent_first`; metric
  `gossip_signal_later_copies_more_hops_total{first="spent"|"relayed"}`.

Pages: `architecture/runtime-invariants.md` (the signal-loss bullet), `docs/features/signal-mesh.md`,
`docs/operations/metrics.md`. Step 2 (relay once more) waits on this count's data.
