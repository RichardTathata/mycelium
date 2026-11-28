## [2026-11-28] ingest | ER8-F1: a per-key subscription survives an eviction and starts from the store's value

The per-key form of ER8's prefix fix. `KvHandle::subscribe` and `ops::kv_subscribe` (two copies, now one function,
`mycelium_core::store::subscribe_key_watch`) read the registered sender and subscribed; an evictor (`apply_and_notify`'s
conditional remove, the GC tick in `src/agent/tasks.rs`) could remove it in between, leaving the receiver on an orphan.
The map now holds `Arc`-wrapped senders and the subscriber confirms with `ptr_eq` in a retry-safe `compute`. Found
while building it: a new sender's first value was read before registration, so a write in between was lost to the
receiver; it now re-reads the store inside `send_if_modified`, under the lock a writer's `send` also takes.

Pages: `concurrency/lock-free-and-atomics.md`. Outside the wiki: `deprecations.md` §TBD-ER8-F1, `CHANGELOG.md`.
