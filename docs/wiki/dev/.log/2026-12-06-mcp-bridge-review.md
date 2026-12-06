## [2026-12-06] ingest | `[[mcp_bridge]]`, the independent review of #905

- **A bridged server proposes names; the node decides** (finding A, the maintainer's decision): a declared bridge
  registers a name only where no other registration on the node is live — `Registrations::register_vacant` /
  `HeldKey::register_written_vacant` (`mycelium-core/src/kv_persist.rs`), checked and registered under one hold of the
  table's lock (row 83; no new lock), its own previous registration excepted so a re-bridge keeps its names. Before,
  a re-bridge made the bridge the newest registration of a native tool's name, and the server took its calls.
  `connect_mcp_server` keeps ER10's newest-wins rule (§137).
- **A parked forward held the tools** (finding C): the bridge task forwarded one call at a time with no bound and no
  view of its cancel, so a server that hung a call kept its tools advertised after the supervisor reported it down.
  `forward_bridged` now races the forward against the bridge's withdrawal and shutdown (`bridge_ends`) and is bounded
  by `BRIDGED_FORWARD_TIMEOUT`, the `/mcp` door's 30 s.
- **A URL's path and query are secret-bearing** (finding B): `BridgeTransport` answers a class (`BridgeFailure`), never
  the client's message (which carried the URL); logs and `/stats` name `scheme://host:port` (`url_origin`).
- Answers read bounded (`read_bounded`, one frame); 256 tools of ≤ 128-byte names; lists compared as sets; the
  credential masked after parsing (`Redactor::mask_json`, the re-review's E) and refused under 8 bytes; duplicate
  URLs compared normalised. Behaviour shared with `connect_mcp_server`: §192.

Re-review (same day): a re-bridge for a changed list **retires** the old task (`McpClientHandle::retire`, `mcp::Ending`)
rather than dropping it, so a forward in flight finishes unless its tool left the list (D); masking moved from bytes
before parsing to the parsed strings, which covers every JSON escape form (E); a redirect refused by the plain client's
policy is `egress_denied`; a refused name is logged in its debug form.

Final check (F): two list changes during one forward lost a tool the server still listed — re-bridge #2 counted the
retiring predecessor as another source. `register_vacant` now takes every id of the bridge's own (current and retiring,
`Supervisor::retiring`, pruned by `Registrations::is_live`), and every probe reconciles the names served against the
names listed less other sources' (`Supervisor::diverged`), re-bridging on any difference.

Lessons: compare what you hold with what you should hold, not only what the peer said last time; and a supervisor that reports a bridge down does not withdraw it unless the task serving it can be stopped where it
waits — check every await in the served loop against the handle's drop, not only the loop's own select.

Pages: `docs/features/mcp-tools.md`, `docs/guide/06-tool-discovery.md`, `docs/guide/deprecations.md` §192,
`docs/operations/crown-jewel.md`, `docs/reference/configuration.md`, `CHANGELOG.md`.
