## [2027-01-01] ingest | a token's name counts only from the gateway that checked the token

- One check, in `gateway_caller::verify_at`, which every reader of a caller context goes through: `verify_received` (`rpc_rx`, the MCP loop and its
  bridge, the LLM door, the SDK serve stream, explain, an embedder's loop) and `verify` (enforcement, cancels, `request_principal`). It stands after the
  signatures and before the replay window, so a refused envelope uses nothing up.
- The issuer is the part of `token:…` up to the first slash. A token's own name can hold a slash, so a later part says nothing.
- A client's certificate cannot name a node's id as the issuer (no `:` in it), so a signed call is never judged by this.
- The reason is one of those after which `/mcp` gives a grant's use back: nothing ran.
- **Open:** an issuer that is a name, `oidc:` without an exchanged token, `federation:`, `anonymous`.
