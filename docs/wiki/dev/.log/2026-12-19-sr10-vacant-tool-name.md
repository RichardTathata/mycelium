## [2026-12-19] ingest | SR10: an installed tool registers only into a vacant MCP name

- **The doors that register an MCP tool name on a node**, found by `grep -rnE "register_mcp_tool|register_written|
  register_gateway_hosted|connect_bridged"` over `src/` and `mycelium-*/src`: the native `register_mcp_tool*` family and
  `connect_mcp_server` (unconditional: the newest serves, ER10), a gateway client's `mcp/provide` stream
  (`register_gateway_hosted`) and a declared `[[mcp_bridge]]` (`connect_bridged` with `declared`) — both vacant-only —
  and the wasm host's catalogue bridge, which was unconditional and is now vacant-only
  (`register_mcp_tool_unstoppable_vacant`). Every one goes through the node's one `Registrations` table and its lock
  (row 83), so a vacancy check and its write are one hold: no TOCTOU between doors. Withdrawal is the handle's
  `HeldKey` (drop or `withdraw`), which writes nothing when it does not hold the key.
- **A vacant-only door needs its own exceptions.** A reinstall, promotion or upgrade registers while its predecessor's
  `HeldKey` may still be withdrawing (the tool task ends on its next poll, not at the drop), so "vacant" must except the
  registrant's own live ids — the declared bridge's `retiring` list, a provide stream's `own`, and now the catalogue's
  `BridgedTools` (lock-order row 89), pruned to the live ids by the registering call so the list never grows.
- **A vacant-only door can rank its sources** (review round 1, M2): a registration is marked *yielding* on the
  `Registrations` record (`kv_persist::Vacancy`), under the same lock as the check, and a higher-ranked door
  (`Vacancy::OverYielding`, the operator's declared bridge) reads it as vacant and registers over it. Ranking lives in
  the one table, not in each door, so it cannot race. A door that connects asynchronously or withdraws on a failed
  probe otherwise loses its name to whatever registers in the gap.
- **A registrant's own-id list is pruned by a withdrawal hook**, run by the tool task after its `HeldKey` withdraws
  (also when the task is dropped unfinished), so it holds only live ids and tests await it rather than a window.
- **A counter in an activation is testable on the test's thread**: `metrics::with_local_recorder` sees only the closure's
  thread, so a counter ticked inside the provisioner's install task is not observable there; call
  `Installed::activate` directly under the recorder.
- Pages: [security](../security.md) (SR4's paragraph), `docs/features/mcp-tools.md`, `docs/features/hosted-components.md`,
  [lock-order](../concurrency/lock-order.md) rows 21 and 89, `docs/operations/metrics.md`, `docs/features/declared-activation.md`, the rule catalogue (`prov.activation` rev 4); upgrade note
  `deprecations.md` §236.
