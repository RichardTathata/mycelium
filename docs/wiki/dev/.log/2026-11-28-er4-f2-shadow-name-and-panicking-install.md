## [2026-11-28] ingest | ER4-F2: a `.shadow` name is refused; a panicking install task releases its reservation

Two pre-existing holes ER4's one-build-per-name guard made worse (`docs/plans/engineering-review-urgent-fixes.md`,
"Found while building"). **A reserved name is refused where it would be held**: `.shadow` is the shadow lane's suffix,
so a line providing `x.shadow` is refused at `InstallableCatalog::from_kv` (counted) and by `provision_round`
(`reserved_name`), not left to collide in the name hold. **A reservation is released however its task ends**: a
drop guard on the install task (`InstallTaskGuard`) stops the loading tier and runs the failed-install removal
(token-ours only, idempotent), and names the end `panicked` when the task did not reach it. tokio catches a task's
panic and then drops its future, so `std::thread::panicking()` is false in the guard's drop — a `finished` flag set
at each ordinary end is what tells the two apart. The provisioner now reads row 21 through a poison (a panic in a
hold leaves the map consistent, and every later round would otherwise panic).

Pages: `concurrency/lock-order.md` row 21 (the guard's removal is the failed-install removal; poison read through).
Outside the wiki: `docs/features/shadow-acceptance.md`, `demand-provisioning.md`, `docs/operations/metrics.md`,
`artifacts.md`, the rule catalogue, `docs/guide/deprecations.md` §TBD-ER4-F2, `CHANGELOG.md`.
