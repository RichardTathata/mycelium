## [2026-12-25] ingest | 3.0: the settings types an embedder builds are `#[non_exhaustive]`

`deprecations.md` §266 lists the types and `tests/settings_types.rs` holds the list CI reads. A new settings type is added
there. The attribute refuses `..Default::default()` too, which entry 6 and the ledger (`v3-contracts-axis.md` §6.6) had
denied; both are corrected. One compile-time guard was lost with it: a unit file's `[group.topology_policy]` mirror can no
longer be made to name every field of `GroupTopologyPolicy`, so
`the_unit_files_topology_policy_names_every_key_of_the_policy` checks it.
