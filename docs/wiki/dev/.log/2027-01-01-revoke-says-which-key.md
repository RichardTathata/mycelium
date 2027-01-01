## [2027-01-01] ingest | the name of a key that an operator can copy

- **A node's key has two names of 64 hex digits:** the pair's id (`tls show`, the CA's issue list) and its Ed25519 half (revocations, the gateway's list). They look alike, and a message
  that named the command printing the wrong one cost the operator the emergency. `tls show` prints both, and `identity revoke --key` takes either.
- **After `tls issue --force` the file shows the new key.** So the command that overwrites it prints the key it replaces, and `GET /gateway/identity/revoke`
  lists the node's keys with the one in use. `identity revoke` asks that before it asks the operator. The node refuses its key in use in any case
  (`revocation::revoke_key`); the CA does not, and `tls revoke` says so where the key is the newest it certified.
- Pages: `docs/features/node-identity.md`, `docs/reference/cli-json.md`, `docs/operations/rbac.md`.
