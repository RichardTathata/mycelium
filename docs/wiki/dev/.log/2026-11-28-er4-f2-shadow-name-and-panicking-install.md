## [2026-11-28] ingest | ER4-F2: a `.shadow` name is refused; a panicking install task releases its reservation

Two pre-existing holes ER4's one-build-per-name guard made worse (`docs/plans/engineering-review-urgent-fixes.md`,
"Found while building"). **A reserved name is refused where it would be held**: `.shadow` is the shadow lane's suffix,
so a line providing `x.shadow` is refused at `InstallableCatalog::from_kv` (counted) and by `provision_round`
(`reserved_name`), not left to collide in the name hold. **A reservation is released however its task ends**: a
drop guard on the install task (`InstallTaskGuard`) stops the loading tier and runs the failed-install removal
(token-ours only, idempotent), and a watcher that awaits the task's `JoinHandle` records `panicked` only on `JoinError::is_panic()` (E1
review, ADV-1: a guard's `finished` flag also fired at a runtime shutdown, which drops the future — a false record;
the watcher is dropped at shutdown too, so the node records only a cause it observed). The provisioner now reads row 21 through a poison (a panic in a
hold leaves the map consistent, and every later round would otherwise panic).

Pages: `concurrency/lock-order.md` row 21 (the guard's removal is the failed-install removal; poison read through).
Outside the wiki: `docs/features/shadow-acceptance.md`, `demand-provisioning.md`, `docs/operations/metrics.md`,
`artifacts.md`, the rule catalogue, `docs/guide/deprecations.md` §TBD-ER4-F2, `CHANGELOG.md`.
