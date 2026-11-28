## [2026-11-28] ingest | ER5-F1: an install serves only once its reservation is confirmed

The remainder of ER5-F1 (`docs/plans/engineering-review-urgent-fixes.md`, decided 2026-11-28): the WASM runtime started
serving inside `install`, so a stale install served for the moment before the completion hold retired it — across
provisioners at a stem restart, beside the replacement build. **Gated activation, not a trait split**: `Installed`
gains a defaulted `activate(&mut self)`; `install` builds everything (compile, instance, `describe`, the tool's
schema) and keeps it pending; the completion hold calls `activate` and then advertises, in one hold, only when the
reservation is the install's own and the provisioner open. A stale install is dropped pending and serves nothing.
`activate` runs under row 21 — registrations and a spawn, all leaves (row 21's text). The rule: **an install promises
to serve only once its own reservation is confirmed**; whoever reserved decides, the runtime only prepares.

Pages: `concurrency/lock-order.md` row 21. Outside the wiki: `docs/features/hosted-components.md`,
`demand-provisioning.md`, `docs/guide/deprecations.md` §TBD-ER5-F1, `CHANGELOG.md`.
