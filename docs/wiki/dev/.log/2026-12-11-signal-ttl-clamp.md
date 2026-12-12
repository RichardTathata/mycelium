## [2026-12-11] ingest | a received signal's hop budget is clamped to this node's `default_ttl` (#960)

The reader clamped a received `Data` / `SignedData` write's TTL to the node's `default_ttl` before forwarding; the
`Signal` arm relayed at `ttl - 1` of whatever arrived. Decided (delegated, checked against Promise Theory): clamp the
signal path the same way — a node's `default_ttl` is its own promise about how far it relays, a peer's TTL is a
request it may limit. Detection beside it: `TransportBounds::signal_ttl_clamped` (`/stats` `signal_ttl_clamped`,
`gossip_signal_ttl_clamped_total`).

- Invariant check: the clamp bounds reach at every scope alike, with the same forward hint, and never reads the scope —
  not conditional forwarding. With one shared `default_ttl` it never binds (every originator emits at its own,
  `ops.rs`), so Individual delivery there is unchanged; pinned by
  `a_signal_within_this_nodes_ttl_is_relayed_as_before_and_not_counted`.
- Enumeration (`grep -rnE "ttl - 1|ttl > 1|fwd_ttl|TTL_OFFSET" mycelium-core/src src mycelium-*/src`;
  `grep -rnE "encode_wire|wire_to_bytes" …` for every re-encode; `grep -rnE "\bttl\s*:"` for every frame built): the
  four relays in `handle_connection` — `Signal` (now clamped), `Data` zero-copy, `Data` previous-version re-encode,
  `SignedData` — each with a test; originations (`ops.rs`'s five signal emits, every `make_gossip_update`) use
  `default_ttl`; the gossip shard (`src/agent/tasks.rs`) and `dispatch_*_try_send` forward bytes and read no TTL;
  anti-entropy entries carry `ttl: 1` and are never forwarded.
- Pages touched: `dev/architecture/runtime-invariants.md` (Individual-scope routing: the hop budget is not a scope
  rule), `dev/operations.md` (the `/stats` row).
- Outside the wiki: `docs/features/signal-mesh.md`, `docs/operations/observability.md`, `metrics.md`,
  `docs/guide/deprecations.md` §212 (the mixed fleet), `CHANGELOG.md`, the rule `signal.forwarding` revision 2
  (`src/rules.rs`, the generated catalogue).
