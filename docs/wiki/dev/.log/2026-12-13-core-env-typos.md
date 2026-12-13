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
  `.rs` under `src/`, `examples/`, `benches/`, `templates/` and every `mycelium-*/` (outside each `#[cfg(test)]` module
  block, found by a brace count that skips string, raw-string and char literals and comments — a test module's `'{'`
  unbalanced a naive count; production code after a test module is kept; no `*_tests.rs`, no `tests/`) for a
  `"GOSSIP_…"` literal and fails on one not known. A name built at run time is refused outright: `"GOSSIP_{…}"`, a bare
  `"GOSSIP_"` (`concat!`, `format!`) and any use of `ENV_PREFIX` outside `config.rs`'s definition and filter (#984's
  review, M1/M2). A stale `ENV_READ_ELSEWHERE` entry fails too. The warning itself is tested in process
  (`warnings_during`, core) and on the binary's stderr (`tests/cli_json.rs`), since #984's review found every test
  still passed with the warning loop emptied (S1). A new reader outside `apply_env_overrides` is
  added to `ENV_READ_ELSEWHERE`. `env_overrides_table_names_every_variable_read` (core) still pins `ENV_OVERRIDES`
  to the function — so the new constants sit *above* `ENV_OVERRIDES`, outside the body that test scans.
- **What the scan does not see:** a non-Rust reader (none today: a repo-wide grep finds no `GOSSIP_` name outside the
  Rust readers and docs), a name split elsewhere (`"GOSS"` + `"IP_X"`) — a `concat!` or `format!` over a bare
  `"GOSSIP_"`, or over `ENV_PREFIX`, is refused — and a misspelt prefix (`GOSIP_…`), which is not looked at. A
  `#[cfg(test)]` attribute marks the next module block only when it stands on its own line (or precedes `mod … {` on
  the same line); `#[cfg(test)] use x;` marks nothing after it (#984's review, round 2).
- The two-domains template set `GOSSIP_UNUSED=1` as an `env` placeholder; it is now `FLEET_NO_NAMED_TOKENS=1`.
- Kubernetes service links inject `<SERVICE>_PORT` and the like: a Service named `gossip…` makes each node warn
  (documented in §221; `enableServiceLinks: false`).

Pages: `dev/operations.md` (the unknown-key paragraph). Outside the wiki: `deprecations.md` §221 (extended, no new §),
`CHANGELOG.md`, `docs/reference/configuration.md`, `docs/features/doctor.md`.
