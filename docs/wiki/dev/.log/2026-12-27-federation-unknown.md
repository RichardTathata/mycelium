# A partner that does not know is not a partner that refused (#1226, #880)

- A federated call enters at the partner's `/a2a` door. A provider that does not answer in time is `-32603` there, not the
  `-32000` of `/mcp` and the raw doors. A fix for `-32000` alone would have changed nothing.
- One table, `src/federation/answer.rs`, says of every code in this crate whether the call may have run. A test reads the
  sources, so a new code fails until it has a row. What is not listed is unknown.
- Under the defaults a caller seldom met it: the client gives up after 30 s, and says unknown; the partner's door waits 120 s.
  It shows with `with_timeouts` past 120 s, and at once for a call its provider stopped.
- `ClientError::Refused` promises that nothing ran. After a failover no gateway can promise that for the one before it.
- A slot taken with `pool.admit` is held by a guard: an early `return`, or a caller that hangs up, gave it back nowhere.
