## [2026-11-29] ingest | ER40: a wiki section id and a proposal key are fresh

Engineering review R27 (wiki). `new_section_id` fed `mint_section_id` a counter that only `propose` advanced and that
restarted at 0 per `Wiki` handle: drafts minted together, concurrent gateway/MCP creations and a restarted node shared
an id, and the curator (grouping by section) merged them over one section's heading and attributes. The proposal key
`{node}-{counter}` restarted at `-0`, so a restart overwrote a queued proposal. The durable finding: **a minted
identity needs a source that advances on minting and survives the minter** — the node's HLC, ticked (reached through
`KvHandle::prepare_write`'s stamp: the public way to tick the node's clock without writing), plus a per-handle
sequence for HLC saturation. Backstop at the one writer: `create: true` (additive) on a proposal from `propose_new`,
re-minted from the proposal key when the id is in use, so re-drains stay idempotent. Residual: the HLC is not
persisted, so restart uniqueness rests on the wall clock not stepping back.

Pages: `companions/wiki.md` (the write path), `owner-signed-records.md` (the proposal row's citation). Outside the
wiki: the feature page `wiki-substrate.md`; `deprecations.md` §TBD-ER40; `CHANGELOG.md`.
