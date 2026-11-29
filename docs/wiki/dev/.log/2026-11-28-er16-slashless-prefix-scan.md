## [2026-11-28] ingest | ER16: a slash-less prefix scan sees every key under it

R8-02 (`docs/plans/external-engineering-review-2026-11-26.md` ER16). The prefix index maps a key's first path segment
to its live keys; the two scans that read it for a caller's prefix (`store::scan_kv_prefix`, behind
`KvHandle::scan_prefix` and `GET /gateway/kv/keys`, and `capability_ops::scan_prefix_kv_with_ts`) took the prefix's
text up to its first `/` — or the whole prefix when it had none — as the bucket. For `"grp"` that is the `grp` bucket
alone: `grpx/…` is in another bucket and a key with no `/` is in none.

**Rule now:** the index is read only for a prefix that names a whole first segment, i.e. contains a `/`
(`store::indexed_segment`); otherwise the scan walks the store. Enumeration (rule 1):
`grep -rn "prefix_index" src mycelium-core/src` — the two scans above (fixed), and `opacity.rs`, `tasks.rs`'s group
roster and `mesh_handle.rs`'s quorum check, which read the index for constant `/`-terminated prefixes (`sys/load/`,
`grp/{g}/`, `sys/quorum/`) and are correct. Tests: `store::tests::a_slashless_prefix_scan_sees_every_key_under_it`,
`http::kv_read_tests::kv_keys_with_a_slashless_prefix_lists_every_key_under_it` (both seen failing first).
