## [2026-11-28] ingest | ER30: what a wiki page read is, and migrations that detect instead of guessing

Engineering review row ER30 (R6-01, R6-03, R6-04, R6-08, R6-09).

- **R6-01, decision D6: the sentence, not the format.** `FsStore`'s manifest names section ids, not versions, so a
  read resolves each to its newest committed object; a replaced section is visible before the manifest, and a page
  read can join two revisions. The claims that said otherwise (`fs.rs` module doc, `store.rs` module doc, `read`,
  `write_page`, `write_pages`, `model.rs` `Manifest`) now say so. `GitStore` reads one commit, and is atomic only for `write_page` /
  `write_pages`: a curator's multi-section edit is a commit per section (review round 1 corrected "reads one commit"
  as if that made it a snapshot; pinned by `a_page_read_between_two_curator_section_writes_is_half_applied` in
  `tests/git_store.rs`). Pinned by
  `a_page_read_returns_each_section_at_its_newest_version_not_a_snapshot_across_sections` (a pin: passes on the old
  code). A revision-consistent read is *Not built* on the feature page; it needs an on-disk format change.
- **R6-09.** `force_write` compares the head's bytes and returns its version when they match, so an identical
  `write_page` publishes nothing — the promise `ingest.rs` and `write_pages` already made.
- **R6-03.** `schema_evolution::apply_rule` checks a rename's destination first: set already, or under a scalar, is a
  `RuleConflict`; the source is restored if `path_set` refuses (`path_set` refuses only before creating anything).
  `try_apply_rules` is all or none; `migrate_value` returns `MigrationError::RuleConflict`; `migrate_payload` counts
  it on `schema_mismatch`. The same unchecked `path_set` result in `Default` is reported too.
- **R6-04.** An integer string coerces to an exact `i64`/`u64`; beyond both it is left unchanged.
- **R6-08.** `SchemaHandle::list_schemas` filters `schemas/migrations/`; the reverse door (publishing a schema id
  under `migrations/`, which `list_migrations` would read) is refused, and `get_schema` does not serve one.

Pages: `dev/companions/wiki.md`, `docs/features/wiki-substrate.md`, guide 12.
