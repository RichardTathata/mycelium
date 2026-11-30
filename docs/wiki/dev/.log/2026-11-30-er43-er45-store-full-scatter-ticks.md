## [2026-11-30] ingest | ER43–ER45: a refused write climbs no rung; a scatter's addresses; replayed tick times

Engineering review rounds 23–28, bucket K.

**ER43 (R23).** The live-entry cap's `LocalApplication::Refused` was produced by the store and read by no writer: the
receipt path appended (the required-sync path fsynced) and gossiped the refused record and answered `Ok`, the gateway's
KV routes answered `{"ok": true}`, and a restart replayed what the node never held. The durable finding: **a rung that
refuses stops the climb** — a writer that applies first must read the application before it hands the record to the
WAL or the fan-out, and a persist-first writer must ask the same question (`store::cap_refuses`) before it persists.
Now `ReceiptError::StoreFull`, `507 store_full` with `application: refused`, and `application` on every 200. The
fire-and-forget writers that answer nothing (mailbox, overlay, capability, opacity, consensus, emergent groups) are
*not built*: they still append and gossip a refused value.

**ER43, review round 1 (S1).** Checking the cap before a persist-first sync is not enough: a write that takes the
last slot during the sync leaves the synced record refused, and replay (under the cap, in WAL order) then keeps the
refused record and drops the acknowledged one. The finding: **a check that must outlive an await is a reservation** —
every new-key apply now takes its slot through one atomic read-modify-write (`KvStore::reserved_slots`), and the
required-sync path holds its slot across the sync. And the WAL logs only what the store applied, inbound too.

**ER44 (R25).** A `filter_map` over caller input dropped bad entries silently; with nothing left the door still
decided and recorded `unknown`. A list is validated whole, before the door decides.

**ER45 (R26).** The replay's paused-clock ticker had its own deadline rule (anchor at first poll, one period per
tick); the recording ran tokio's (anchor at creation; `Burst`/`Delay`/`Skip` after a late tick, 5 ms tolerance). A
seam that replays a library's timing must copy the library's rule, not approximate it — `sim_seam::next_deadline`.

Pages: `dev/architecture/runtime-invariants.md` (Persistence, invariant 1: a refused apply stops the climb). Outside the wiki: feature pages
`durability-receipts.md`, `service-calls.md`, `replay.md`; `contracts-receipts.md` §8; `configuration.md`
(`max_store_entries`); `what-is-proven.md`; `deprecations.md` §171–§173; `CHANGELOG.md`; the plan's rows ER43–ER45.
