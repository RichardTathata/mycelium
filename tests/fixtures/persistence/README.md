# Golden on-disk persistence fixtures (V2 gate, contracts axis)

One directory per KV on-disk format (every directory but the `identity-journal-*` goldens, excluded by name): `wal.bin`, `snapshot.bin` and
`expected.json`, the live values and tombstoned keys a replay must produce.

`golden_fixture_replays_every_on_disk_format_of_this_major` (`mycelium-core/src/persistence.rs`) replays the directories
here through the production `replay` + LWW apply path in CI, but for those that 3.0 refuses.

- `kv-frames-1/` — 3.0's. Regenerate only with that writer: `cargo test -p mycelium-core regenerate_golden_fixture_kv_frames_1 -- --ignored`.
- `fixint-v1/` — 1.0's to 2.x's: `u32le`-length-prefixed `SyncEntry` records, and a snapshot of one `{ snapshot_hlc, entries }`. **3.0 refuses it by name**, and
  these files are what that is shown on.

**A format change within a major adds a directory; it never edits one**, and every released file of that major must keep replaying.
Record: `docs/design/contracts-receipts.md` §9.

## The identity journals (identity-and-lifecycle I2, PR 2a; #805's review F6)

`identity-journal-v1/` pins one entry of every variant of the two node-local identity journals, as hex, one
`<variant> <hex>` line each: `revocations.hex` (`identity/revocations.journal`: `Counted`, `Saturated`, `Anchor`, `EndedByCa`) and
`client-certs.hex` (`identity/client-certs.journal`: `Raised` — the pre-I2 entry — `Saturated`, `Published`,
`RaisedWithCert`). `the_identity_journal_entries_are_pinned` (`src/agent/revocation.rs`) and
`the_client_cert_journal_entries_are_pinned` (`src/agent/client_cert.rs`) encode each entry and compare the bytes, decode
each line back, and show that a reader with the variants before this release refuses (and so skips) the new ones while
reading the old ones — a variant reordered or inserted in the middle fails them. **Add a line for a new variant; never edit
one.** The compaction of `revocations.journal` (identity-and-lifecycle I2, PR 2b-1) adds no variant and changes no
encoding — a compacted journal is the same frames, fewer of them — so it adds no line here; its temporary,
`revocations.journal.compact`, is never read (a start removes one a crash left).
