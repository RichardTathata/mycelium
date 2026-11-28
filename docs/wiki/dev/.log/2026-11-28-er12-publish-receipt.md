## [2026-11-28] ingest | ER12: the artifact publish route names the rung its write reached

`mycelium-wasm-host/src/gateway.rs` `gw_publish` wrote the catalogue line with `publish_installable` (`kv.set`) and
answered `503 not written` on `false`, which also covers *applied locally, gossip hand-off refused*. It now uses
`KvHandle::set_with_receipt`, the path `src/agent/http/kv.rs` uses, and answers the receipt's local rungs; a `503`
only when the receipt says the value is not current (refused, superseded) or the write was rejected before applying.
No `floor_*` pin covered this route; the receipts ADR's rule (an ack names its rung and nothing above) is what it now
keeps. The librarian's own `publish_installable` calls still ignore the bool.

Pages: `docs/features/artifact-library.md`, `docs/guide/deprecations.md` §TBD-ER12, `CHANGELOG.md`.
