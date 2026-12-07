## [2026-12-06] ingest | #895: a dial that connects to itself is refused and counted

- **Root cause.** `run_peer_writer` dialled with `TcpStream::connect` and kept whatever connected. On Linux a connect to
  a closed local port can self-connect (ephemeral source port = destination port, TCP simultaneous open); the writer
  took it as live and held the down peer's `ip:port` without `SO_REUSEADDR`, so the peer could not bind its own port.
  The writer's indefinite reconnect to a down peer makes a per-dial rarity likely over a node's life.
- **Enumeration** (the grep in PR's body: `TcpStream::connect|TcpSocket::new_v|connect_timeout(|reqwest::Client|
  Client::builder()|HttpConnector` over the library crates, tests excluded). Sockets the node owns: the peer writer and
  control lane (`mycelium-core/src/writer.rs`), the effects HTTP destination (`src/effects/http.rs`), the activation
  egress proxy's `CONNECT` upstream (`mycelium-wasm-host/src/activation_egress.rs`) — all guarded. `reqwest` clients
  (federation, MCP and the declared bridge, A2A, LLM, OIDC, bulk, egress credentials, `declare`, `dev_consent`,
  `capability_config`, the wasm host's `http_source` and egress forwarding, `mycelium-reason`'s Ollama,
  `mycelium-agentfacts`): the socket is not reachable, and the protocol refuses the echo — no hang, no pooled socket,
  but hyper's plain FIN close leaves the port in `TIME_WAIT` (~60 s) after the request; the egress proxy's plain-HTTP
  forward answers `502 upstream_failed` for the same event. SWIM is UDP from the node's bound port. The two `TcpSocket::new_v*` sites in `src/agent/{tasks,http/mod}.rs`
  are listeners.
- **The rule:** `mycelium_core::self_connect::check(socket)` after the connect, before a byte (it compares `local_addr`
  with `peer_addr` and resets a self-connected socket, zero linger); a
  failure is the dial's failure, counted where the caller counts (`outbound_self_connects_refused`, `/stats`,
  `gossip_outbound_self_connects_total`; the proxy's `refused`). Recorded on
  [runtime-invariants](../architecture/runtime-invariants.md); upgrade note `deprecations.md` §193.
- **Fail-first:** the Linux test binds the writer's dial to the peer's own address (a certain self-connect); with the
  guard neutralised the writer kept the socket and the peer's bind failed `AddrInUse`.
- **Review follow-up (2026-12-06):** the effects HTTP destination and the egress proxy's `CONNECT` upstream gained
  Linux tests through the same kind of dial hook (`a_self_connected_dial_is_refused_as_failed_before_anything_is_written`,
  `a_self_connected_connect_upstream_is_refused_and_counted`), each failing first on CI with its check removed. The
  guard is not the remedy for a down peer's port: a legitimate connection can draw it as an ephemeral source port, and
  two writers can cross-connect; #904 (peer ports out of the ephemeral range) is.
