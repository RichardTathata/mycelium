## [2026-12-25] ingest | `gateway_caller_profile` removed (3.0.0)

A gateway has no mode in which it makes a client's call as itself. `GatewayCallerProfile`, the field, the start-up
warning and the three places that branched on it (the dispatch, `promises_envelopes`, the OIDC exchange) are gone;
`promises_envelopes` is now *this node has an HTTP port*.

- **A removed setting is not an unknown key.** Unknown keys and variables are warned about, never refused (§221), so
  dropping the field alone would have turned `legacy` into a line in a log. `check_removed_caller_profile` refuses it by
  name in `parse_file_text` and `apply_env_overrides`. The next setting whose removal changes behaviour needs the same.
  A hidden field that refuses at deserialisation does not fit: `unknown_keys` needs every field to serialise back.
  So `toml::from_str::<GossipConfig>` in an embedder's code is told nothing.
- **The sender with no envelope in tests is a node with no HTTP port**, not a mode: `call_admission_tests`' `Opts`.
- **What still names the node** is a companion's own RPC behind its HTTP route, and `/gateway/explain`: in the self
  envelope, unchanged by this removal. Open: whether those should carry the client.

Pages: `security.md`, `docs/features/gateway-caller-identity.md`, `docs/operations/rbac.md` §7, `deprecations.md`
§TBD-caller.
