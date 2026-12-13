## [2026-12-13] ingest | The node configuration warns about an unknown key, by dotted path

The *not built* item §219 left (a misspelt key under the node configuration's `[topology_policies.<group>]` loaded as
the default), taken for the whole `GossipConfig`. One core PR (`node-config-unknown-keys`; `deprecations.md` §221).

- **Warn, not refuse** (decided before the PR): a node rolled back to an older release must still start from a
  configuration written for a newer one. The unit file refuses (§218, §219); the node's start-up file warns.
- **Mechanism, no new crate** (`serde_ignored` is not in the tree): `GossipConfig::unknown_keys(text, &parsed)` diffs the
  file's `toml::Value` against the parsed configuration serialised back. **Durable rule:** this holds only while every
  `GossipConfig` field (and its tables') serialises under the name it deserialises from — no `skip`, `rename`, `alias`
  or `flatten`; one exception handled by name, `[oidc]` held opaque (`OidcNotInBuild`) in a build without `compliance`.
- **Entry points:** `load_from_file` (the `mycelium` binary's `-c`, `test --faults --config`, `mycelium-stem --config`,
  the templates) through `parse_file_text`, which logs each key once per load; `mycelium doctor` parses through the same
  function and reports `unknown_keys`. **The warning is only as visible as the program's `tracing` subscriber:** the
  templates install none, so their users see the keys through `mycelium doctor node.toml`; and "once" is per load — the
  two-domains template loads each node's file more than once per process, so it holds only for single-load binaries.
- **False negatives, by construction:** a misspelt map-entry name (`topology_policies.<group>`,
  `oidc.group_scopes.<group>`) is a key the map accepts; a value parsed into a non-table is not descended into; a
  serialise-back or reparse failure yields an empty list (unreachable with today's types).
- **The false-positive guard's coverage, by test** (#981's review, rounds 1–2): `a_correct_node_config_names_no_unknown_key`
  loads a fully populated file (the default serialised, plus an overlay) and checks it two ways. *Structurally, from the
  deserialize side:* a test-only recording `Deserializer` (`field_recorder`) captures the `FIELDS` serde's derive passes
  to `deserialize_struct` for `GossipConfig` and every table type it reaches (Options as `Some`, one sequence element,
  one map entry), and every such field must be in the file at its path — so a field read but not serialised back
  (`skip_serializing`, a skipped `skip_serializing_if` default), which `unknown_keys` would falsely report, fails by
  name. *By value:* the parsed configuration as JSON holds no `null` and no empty array or map, and it serialises back to
  TOML at all. *By source* (round 3): `the_config_types_serialise_every_field_and_no_enum_carries_data` refuses any
  `skip_serializing`, `skip_serializing_if`, `serialize_with` or `serde(with` anywhere in `config.rs`'s code above its
  tests (a whole-text match, so a multi-line or `cfg_attr` attribute cannot slip past) and any data-carrying enum variant there — the two
  assumptions of the serialise-back diff. **What the file guard does not see:** a `skip_serializing_if` that skips only
  some values (the source scan catches it); fields of an enum's later variants (the recorder follows only the first;
  data enums are refused by the scan); a `#[serde(flatten)]` table, or any table not in the test's "reaches" list, if
  the recorder failed to reach it. A custom `Deserialize` that rejects the recorder's placeholders fails it loudly. CI runs `mycelium-core`'s lib tests without `compliance`, so its `[oidc]` half runs
  field by field only locally. `Doctor` became `#[non_exhaustive]` in the same PR. The `GOSSIP_*` overlay is a fixed list (a misspelt variable is not detected, *not built*);
  KV readers of shared types stay lenient.
- Pages touched: `dev/operations.md` (the ER37 paragraph's not-built line). Outside the wiki: `deprecations.md` §221,
  `CHANGELOG.md`, `docs/reference/configuration.md` (conventions), `docs/features/doctor.md`.
