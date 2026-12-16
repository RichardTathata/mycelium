## [2026-12-15] ingest | A watch's expiry wake comes from the clock read its view was judged at

`a_refresh_moves_the_expiry_boundary_and_a_quiet_one_expires` failed under load ("a quiet requirement leaves demand").
Reproduced once in 160 runs beside 30 CPU burners (load average 160): the advertisement stamped `t`, the requirement
`t + 1`, both with a 600 ms window; the advertisement's `Removed` came at `t + 602`, and a second later `watch_demand`
still counted the demanding node.

- **Cause (product):** every expiry-waking loop (`watch_capabilities`, `watch_requirement`, `watch_wiring`,
  `watch_demand`, `declare_requirement`'s consolidated opacity watcher, an emergent group's `requires` loop) judged its
  view at one `now_ms()` and computed `next_freshness_change_ms` at a later one. The demand watch woke at `t + 601`,
  judged the requirement fresh (600 ms old), then read the clock again at `t + 602`: the requirement was stale by then,
  so `freshness_change_ms` returned "never changes" and no wake was armed. The watch kept the stale requirement until
  an unrelated write.
- **Durable rule:** a loop that sleeps until its view next changes computes that instant from the clock read **before**
  it judged the view (or the same read), never a later one. A boundary computed from an earlier instant is at worst in
  the past, which costs one wake at the 10 ms floor; one computed from a later instant can skip a transition the view
  has not shown.
- **Fix:** each loop reads `judged_at` before its evaluation (and the initial evaluation's instant before the task is
  spawned) and passes it to its `next_change`. Test-only hook `TEST_JUDGE_LAG_MS` lags a node's loops between judging
  and computing the wake. Fail-first: with the wake read after the lag (the old order), all six loops missed the second
  of two expiries 150 ms apart (three new tests, every watch named); with the fix, all pass.
- **The first wake too (#1011's review):** the lag is also applied between each loop's initial judgement and its
  first wake. Fail-first: with every `next_change(.., initial_judged)` read at `now_ms()`, all four watches missed an
  expiry 150 ms after they started. Not covered: the opacity watcher's and the group loop's initial wake, which an
  event decides first in practice (`declare_requirement` notifies the watcher before spawning it).
- **Clock reads:** each loop reads the wall clock as many times per wake as before, except `watch_capabilities`
  (3 → 2: the judgement's read now serves the view and the wake) and the group `requires` loop, which reads none
  when it has no requirement (`(!requires.is_empty()).then(now_ms)`, #734's replay hazard).
- **Sibling (same family, fixed here):** `watch_requirement`, `watch_wiring`, `watch_demand`, the group `requires` loop
  and `watch_mesh_states` took their initial snapshot before subscribing; a prefix subscription is a fresh channel, so
  a write in the gap was missed until the entry's next write. Each subscribes first now. Enumerated by
  `grep -rn "kv_subscribe_prefix_with_predicate(\|subscribe_prefix_on_kv(\|kv_subscribe_prefix(\|kv_subscribe(" src`:
  the other sites (`watch_capabilities`, the opacity watcher, mailboxes, the log stream, the identity and capability
  group watchers, `advertise_locality`, `peer_load_rx`, `consensus_rx`, electorate records) subscribe first or read
  the receiver they subscribed. Fail-first: a test hook (`TEST_AFTER_SNAPSHOT`) writes in the gap; with each
  subscription planted back after it, the three watches, the group member and `watch_mesh_states` missed the write.
- Pages touched: `dev/architecture/runtime-invariants.md` (the two orderings, a new section). Outside the wiki:
  `docs/features/capability-discovery.md`, `CHANGELOG.md`.
