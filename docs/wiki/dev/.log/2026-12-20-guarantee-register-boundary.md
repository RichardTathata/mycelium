## [2026-12-20] ingest | a guarantee registration reads the boundary under the registry's lock

**What:** `guarantee::register` read `started` before taking `TaskCtx::guarantees`. A registration that saw the
boundary unpassed, then waited on the lock while `start()` marked it and computed its report, was pushed after the
report and returned `Ok`: absent from the startup report and the profile check. It now reads `started` under the lock.
`resolve_ignoring_role` called the resolver with the lock held, against the lock-order table's row 52; it now clones
the resolver out and calls it after the guard drops, as `report` does.

**Durable knowledge:** an "after the boundary" refusal is atomic with the boundary only when it is read under the lock
the boundary's reader takes (the shape of SR3's `host_policy::seal`); a flag checked before the lock is a stale read.
Pages touched: `concurrency/lock-order.md` row 52.
