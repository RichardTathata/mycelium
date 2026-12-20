## [2026-12-20] ingest | SR6: the shadow lane's state apart from the incumbent's

- **The invariant:** a shadow-lane install (an unaccepted proposal, D20) is confined to the namespace `{ns}.shadow`,
  not its entry's `{ns}`: KV `comp/{node}/{ns}.shadow/…`, signals `comp/{ns}.shadow/…`. Its advertised name and call
  kind stay `{ns}/{name}.shadow` and `cap.invoke/{ns}/{name}.shadow`. The one place it is decided is
  `state_namespace` (`mycelium-wasm-host/src/runtime.rs`), read by the first instance's state and by every replacement
  (`Served::fresh`); `HostState.namespace` is the one field the KV imports and `mesh.emit` read.
- **The reserved namespace:** a catalogue line whose namespace ends `.shadow` would share a shadow's state, so it is
  refused as a `.shadow` name is (ER4-F2): at `from_kv` (counted `shadow_namespace`) and by `provision_round`, the
  presence floor included (`reserved_name`).
- **The entry points, enumerated:** the WIT world imports only `kv.get/set/delete`, `mesh.emit` and `log` — no
  subscription — and every one reads `HostState.namespace`, which the library builds only in `install_state`
  (grep `HostState::new` outside tests). The blob runtime has no KV or signal API. Not covered: the hand-wired path
  (`WasmHost::provision_for`, the coop examples) takes a caller-built `HostState` and knows no proposal flag (SR8); the
  loading tier a shadow's install advertises is `cap/{node}/{ns}/loading`, an advertisement,
  not state.
- **Where the emit half is pinned:** at the instance's constructor (`install_state` over `state_namespace`), not through
  a guest — no committed fixture emits.
- Pages: [security](../security.md) (the SR4 paragraph), `docs/features/shadow-acceptance.md`, guide 16,
  `docs/guide/deprecations.md` §237, the plan's SR6 row.
