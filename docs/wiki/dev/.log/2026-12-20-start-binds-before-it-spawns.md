## [2026-12-20] ingest | a refused start leaves nothing running

**What:** `start()` binds the gateway's port and resolves its TLS material (`http::prepare_gateway`, via
`GossipAgent::bind_gateway`) and binds the SWIM UDP socket (`bind_swim_socket`) right after the state moves to
`Running`, before the WAL is replayed and before any listener or loop. A gateway that reuses the node identity
certificate is resolved later (`PreparedGateway::resolve_node_identity`), when that identity is loaded; that step
cannot fail for a configuration `prepare_gateway` accepted.

**Durable knowledge:** the 2026-10-03 rule (resolve what can fail before the task is spawned) holds per task, not
per `start()`: the gateway's preparation ran after the gossip listener and four loops, so its refusal left them
running, the gossip port held (`SO_REUSEPORT` let a retry bind it again) and a second `start()` panicked in
`start_gossip_loop` ("gossip loop started twice"). Order inside `start()` is part of the contract: a step a host can
refuse comes before the first spawn. The persistence directory and its ownership lock are taken before the binds, so a
second agent on one directory is still refused for the shared WAL by name, not for a port (R2's
`a_second_agent_on_one_persistence_path_refuses_to_start_naming_the_owner` caught the first ordering). Not built: the
refusals between the binds and the gossip listener — replay and the journals, the startup snapshot (after the WAL writer is
spawned), the TLS identity steps (after it too, with `[persistence]`) and the bulk trust (after the identity watcher) —
return without resetting the state to `Idle`, so a retry is refused as `AlreadyRunning`, and none tears down what it
spawned.
