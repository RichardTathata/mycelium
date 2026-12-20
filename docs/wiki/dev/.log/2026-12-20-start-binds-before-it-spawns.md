## [2026-12-20] ingest | a start refused for a port holds no port and runs no loop

**What (#1062):** `start()` binds every port it uses — the gossip listener's sockets (`bind_gossip_sockets`), the SWIM
UDP socket (`bind_swim_socket`), the gateway's port with its TLS material (`bind_gateway` → `http::prepare_gateway`) —
right after the persistence directory and its `OwnershipLock` are taken, before replay, the TLS identity and any spawn.
The TCP sockets are bound, not listening; they listen (`start_listener`, `PreparedGateway::ready`) just before the
accept loops are spawned, so a connection during replay is refused as before, not queued. A gateway that reuses the
node identity certificate takes it up in `ready`, once the identity is loaded.

**Durable knowledge:** the 2026-10-03 rule (resolve what can fail before the task is spawned) holds per task, not per
`start()`: the gateway's preparation ran after the gossip listener and four loops, and the gossip bind after the WAL
writer and the identity watcher. A refused bind left them running: the gossip port held (`SO_REUSEPORT` let a retry
bind it again, then `start_gossip_loop` panicked "gossip loop started twice"), or the WAL's ownership held, so every
retry was refused as "one agent per persistence directory" with no other agent there. Order inside `start()` is part
of the contract: a step a host can refuse comes before the first spawn. Ownership stays ahead of the binds, so a second
agent on one directory is refused for the shared WAL by name (R2), not for a port. Bind-then-listen-late keeps the
port held without accepting.

**Not built:** the refusals between the binds and the gossip listener — replay and the grant journals, the startup
snapshot (after the WAL writer is spawned), the TLS identity steps (after it too, with `[persistence]`), the bulk
trust (after the identity watcher), and a `listen` that fails on a port already bound — return without resetting the
state to `Idle` (all but `listen`) and none tears down what it spawned. Before the `Running` transition `start()` has
already marked its boundary, sealed the host policy and, with `gateway` + `tls`, started the run-once call-issuer
loops; none holds a port.
