## [2026-12-20] ingest | a start refused for a port holds no port and runs no loop

**What (#1062):** `start()` binds every port it uses — the gossip listener's sockets (`bind_gossip_listeners`), the SWIM
UDP socket (`bind_swim_socket`), the gateway's port with its TLS material (`bind_gateway` → `http::prepare_gateway`) —
right after the persistence directory and its `OwnershipLock` are taken, before replay, the TLS identity and any spawn.
The TCP ports listen from the bind, so a connection made during replay queues in the backlog until the accept loops
are spawned. A gateway that reuses the node identity certificate takes it up in `PreparedGateway::ready`, once the
identity is loaded.

**Durable knowledge:** the 2026-10-03 rule (resolve what can fail before the task is spawned) holds per task, not per
`start()`: the gateway's preparation ran after the gossip listener and four loops, and the gossip bind after the WAL
writer and the identity watcher. A refused bind left them running: the gossip port held (`SO_REUSEPORT` let a retry
bind it again, then `start_gossip_loop` panicked "gossip loop started twice"), or the WAL's ownership held, so every
retry was refused as "one agent per persistence directory" with no other agent there. Order inside `start()` is part
of the contract: a step a host can refuse comes before the first spawn. Ownership stays ahead of the binds, so a second
agent on one directory is refused for the shared WAL by name (R2), not for a port. **Bind and listen together:** on
Linux a bound TCP socket that does not listen does not hold its port — with `SO_REUSEADDR` on both sides,
`inet_bind_conflict` skips a socket not in `TCP_LISTEN` (socket(7)), and std, Go, nginx and asyncio all set it — so a
bind-now, listen-later split lets another process take the port in between and moves the refusal back after the spawns.
macOS (BSD) refuses the competitor, so a local run cannot show it (#1062's review, round 2).

**Not built (#1069):** the refusals between the binds and the accept loops — replay and the grant journals, the startup
snapshot (after the WAL writer is spawned), the TLS identity steps (after it too, with `[persistence]`), the bulk
trust (after the identity watcher) — return without resetting the state to `Idle`, and none tears down what it
spawned. Before the `Running` transition `start()` has
already marked its boundary, sealed the host policy and, with `gateway` + `tls`, started the run-once call-issuer
loops; none holds a port.
