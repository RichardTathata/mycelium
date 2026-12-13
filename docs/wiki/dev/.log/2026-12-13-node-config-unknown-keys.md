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
  the templates) through `parse_file_text`, which logs each key once; `mycelium doctor` parses through the same function
  and reports `unknown_keys`. The `GOSSIP_*` overlay is a fixed list (a misspelt variable is not detected, *not built*);
  KV readers of shared types stay lenient.
- Pages touched: `dev/operations.md` (the ER37 paragraph's not-built line). Outside the wiki: `deprecations.md` §221,
  `CHANGELOG.md`, `docs/reference/configuration.md` (conventions), `docs/features/doctor.md`.
