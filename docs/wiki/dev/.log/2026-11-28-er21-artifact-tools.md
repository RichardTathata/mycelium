## [2026-11-28] ingest | ER21: the artifact tools — review kept on republish, newest row, damaged blob, TOML escaping

`catalog.rs` `Manifest::upsert_republished` carries a row's acceptance onto a byte-identical re-signed entry (ed25519
signatures are deterministic, so re-signing the same content gives the same line) after `verify_acceptance` passes over
the new entry; `tools::publish` and `object_store_source::publish_to_store` use it. `tools::verify --descriptions`
reads the last manifest row of a capability. `artifact.rs` `FsLibrarySource::store` checks an existing blob by size,
then by a hash streamed in 4 MiB pieces through its own `fetch_range` (no new `std::fs` site), and replaces a damaged
one. The cost weighed (plan §6.1): a full read of the stored blob per republish — the publish already reads and hashes
the whole source into memory, so the work stays linear, the memory one piece. `tools::render_entry` writes TOML basic
strings and quotes keys TOML cannot hold bare; `inf`/`nan` floats as TOML spells them. Not built: the blob-reuse gap
(D4: reproduce before ranking). Not changed: a store publish always re-PUTs the blob, so it has no damaged-blob gap.

Pages: `docs/operations/artifacts.md`, `docs/features/artifact-library.md` (*Not built*), `CHANGELOG.md`.
