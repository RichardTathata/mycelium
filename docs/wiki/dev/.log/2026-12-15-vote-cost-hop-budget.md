## [2026-12-15] ingest | The full-mesh vote-cost flake was a spent hop budget, not a loss

`vote_sends_in_a_full_mesh_are_the_models` failed in CI on a docs-only PR (#1004's run, the strict `compliance,a2a`
lib suite) at `N = g = 7`, `grpse`: "the votes never settled", with `relays_hops_spent` 2 and every loss door at 0.

- **Cause (from the failure's counts):** one voter's two vote frames for one slot each entered 6 shards of 7 and cost
  31 sends of 36, yet were admitted at all six other members. One member heard them first at TTL 1, through a
  five-link chain of first arrivals (origin TTL 5, each relay one less), ahead of the origin's direct copy. It admitted
  them, relayed them to no one (`connection.rs`, the signal arm: relay only if the budget is above 1), and its seen-set
  then dropped the direct copy. #953's earlier "6 of 7, 31 of 36" failure was the same mechanism; that issue guessed a
  full shard and added the `relays_hops_spent` counter that named it this time.
- **Durable rule:** the hop budget bounds the **chain of first arrivals**, not the graph's distance. In a full mesh
  that chain is at most `n − 1` links, so `default_ttl ≥ n` means every member relays. The default 5 does not
  guarantee that at `n ≥ 6` (a five-link chain of first arrivals needs six nodes, and spends it).
- **Fix (test-only):** the test's full mesh sets `default_ttl = max(5, n)` and asserts that no relay spent its budget.
  Fail-first: with the budget planted at 1, the original test failed deterministically at the same assertion
  (`(0,0,0,0,60)`). With it planted at 2 in the fixed test, it failed in 6 of 6 runs, at the settle or at the new
  assertion. The fixed test passed 20 of 20 looped runs under load.
- **Production:** unaffected. In a full mesh every member already had a direct copy. In a partial mesh, the dropped
  later copy with budget left, so that the node relays nothing, was written down nowhere before this PR (neither `runtime-invariants.md` nor `signal-mesh.md` said it): it is now, in both, and `signal-mesh.md` names it under *Not built*.
- Pages touched: `dev/architecture/runtime-invariants.md` (the hop-budget sentence). Outside the wiki:
  `docs/design/consensus-votes-individual.md` §6.1, `docs/features/signal-mesh.md` (*Not built*), `CHANGELOG.md`.
