## [2026-12-13] ingest | An unknown `GOSSIP_*` environment variable is warned about (§221's environment half)

The *not built* item #981 left in `deprecations.md` §221 ("a misspelt variable is not detected"), taken. One core PR
(`core-env-typos`).

- **Mechanism.** `GossipConfig::unknown_env_vars_in(names)` (pure) keeps the names with `ENV_PREFIX` (`GOSSIP_`) that
  are in neither `ENV_OVERRIDES` (what `apply_env_overrides` reads) nor `ENV_READ_ELSEWHERE` (read outside it: the
  binary's `GOSSIP_RECORD_BUNDLE_DIR` and `GOSSIP_RECORD_SEED`, `src/main.rs`). `apply_env_overrides` logs each at
  `warn!` per call and goes on — warn, never refuse, for the same rollback reason as the file's keys. Every door that
  applies the environment goes through it (`load_from_file`, `src/main.rs` with no `-c`, `src/faults.rs`,
  `mycelium-stem`, `src/doctor.rs`, embedders and the examples that call it). `mycelium doctor` reports
  `unknown_env_vars` beside `unknown_keys`.
- **Durable rule: the known set cannot drift from the readers.** `every_gossip_env_var_read_in_the_workspace_is_known`
  (`src/doctor.rs` tests — the `mycelium` crate sees the whole workspace from `CARGO_MANIFEST_DIR`) scans every non-test
  `.rs` under `src/`, `examples/`, `benches/`, `templates/` and every `mycelium-*/` (above `mod tests`; no `*_tests.rs`,
  no `tests/`) for a `"GOSSIP_…"` literal and fails on one not known; a name built at run time (`"GOSSIP_{…}"`) is
  refused outright, and a stale `ENV_READ_ELSEWHERE` entry fails too. A new reader outside `apply_env_overrides` is
  added to `ENV_READ_ELSEWHERE`. `env_overrides_table_names_every_variable_read` (core) still pins `ENV_OVERRIDES`
  to the function — so the new constants sit *above* `ENV_OVERRIDES`, outside the body that test scans.
- **What the scan does not see:** a non-Rust reader (none today: a repo-wide grep finds no `GOSSIP_` name outside the
  Rust readers and docs), a name assembled with `concat!` or from parts not starting `"GOSSIP_`, and a misspelt prefix
  (`GOSIP_…`), which is not looked at.
- The two-domains template set `GOSSIP_UNUSED=1` as an `env` placeholder; it is now `FLEET_NO_NAMED_TOKENS=1`.

Pages: `dev/operations.md` (the unknown-key paragraph). Outside the wiki: `deprecations.md` §221 (extended, no new §),
`CHANGELOG.md`, `docs/reference/configuration.md`, `docs/features/doctor.md`.
