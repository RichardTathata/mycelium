# Mesh mTLS and signed writes

## What it is

With a `[tls]` table, in a build with `tls`, the gossip mesh is mutually authenticated: every peer presents a
certificate the fleet CA signed, a node joins by holding one, and a removed or revoked member is refused at the
handshake. A reconnect is a full handshake, never a resumed session. On top of the transport, every KV write frame is
signed by its writer, and a TLS node refuses an unsigned or bare-signed frame, so a member cannot write as another by
not signing. Peer admission is the CA, never `cluster_name` ([things called admission](../guide/00-concepts.md#admission)).

**Key exchange.** Every mesh handshake offers the hybrid group `X25519MLKEM768` (X25519 + ML-KEM-768) first, on an
explicit aws-lc-rs provider (`mycelium_core::tls::crypto_provider()`), never the process default; two nodes of this
release negotiate it, and a classical-only peer still connects on X25519 ([post-quantum plan PQ1](../plans/post-quantum.md#pq1)).
That is post-quantum *confidentiality in transit* for those sessions; the certificates, the identity and every
signature stay classical (Ed25519) until [PQ3](../plans/post-quantum.md#pq3).

## When to use it, and when not

- **Use it when** a fleet runs anywhere but one trusted host: it is the base every identity, revocation, audit and
  profile guarantee stands on.
- **Not when** you expect it to authenticate anti-entropy: a state reply's entries carry no author and are applied
  by last-writer-wins ([what-is-proven § anti-entropy](../operations/what-is-proven.md#anti-entropy-entries-authenticated)).

## Turn it on

Build with `tls` (on `mycelium` and `mycelium-core`; the published node has it) and set the table. The two-domain
scaffold's [`kitchen-gw.toml`](../../templates/two-domains/nodes/kitchen-gw.toml), which CI's two-domains job starts,
sets `[tls]` with a certificate issued off-node.

- [`tls`](../reference/configuration.md#tls): `auto_cert_dir` alone generates a CA and certificates for development, a fleet of its
  own; nodes meant to peer share the directory;
  `cert_pem` and `key_pem`, with only the CA's certificate in `auto_cert_dir`, take a certificate issued off-node,
  which keeps the CA key off the node
  ([node identity](node-identity.md)).
- `mycelium tls ca` and `mycelium tls issue`, in [`src/main.rs`](../../src/main.rs): make the fleet CA and issue a
  node's certificate where the CA key is; `mycelium tls show` says what a file is. With `--format json` each, and `tls pin`, prints one document, schema
  `mycelium.tls/1`, of paths and SPKI fingerprints only — never a key
  ([the CLI's JSON documents](../reference/cli-json.md#mycelium-tls----format-json--myceliumtls1);
  `each_tls_subcommand_as_json_matches_its_golden_and_carries_no_secret` in [`tests/cli_json.rs`](../../tests/cli_json.rs)).
- `an_unsigned_data_frame_is_refused`, in [`src/lib_tests.rs`](../../src/lib_tests.rs).
- `the_mesh_negotiates_the_hybrid_group_both_ways` and `a_classical_only_peer_still_connects_on_x25519`, in
  [`mycelium-core/src/tls/provider_tests.rs`](../../mycelium-core/src/tls/provider_tests.rs), and
  [`mycelium-core/tests/tls_process_default.rs`](../../mycelium-core/tests/tls_process_default.rs) (a classical process
  default an embedder installed first does not lower the mesh's group).

## See it work

No runnable example exists: the [example index](../../examples/README.md#the-capability-matrix) has no row for mTLS on
its own, and many of its examples run on a TLS mesh. The end-to-end run is a test in
[`src/lib_tests.rs`](../../src/lib_tests.rs): `a_revoked_keys_certificate_is_refused_at_a_peers_handshake`.

## What it guarantees, and what it does not

- **Two fleets' nodes refuse each other by name**, `other_fleet`, at the node that dials
  (`nodes_of_two_fleets_refuse_each_other_by_name`, in
  [`mycelium-core/src/tls/cert_golden_tests.rs`](../../mycelium-core/src/tls/cert_golden_tests.rs)).
- **Guarantees:** [`mesh.tls`](../reference/guarantee-catalogue.md#mesh.tls) — every peer presents a certificate the
  fleet CA signed; [`mesh.signed_writes`](../reference/guarantee-catalogue.md#mesh.signed_writes) — an unsigned or
  bare-signed KV write frame is refused. No setting changes that: with `[tls]` a node refuses every unsigned write that is
  gossiped to it, without it none, and a node whose file names
  the removed `kv_require_signed_frames` does not start
  (`a_removed_setting_is_refused_by_name_from_the_file_and_from_the_environment`, [`mycelium-core/src/config.rs`](../../mycelium-core/src/config.rs)).
- **Not built:** post-quantum signatures — the identity, the fleet CA and signed writes are Ed25519, and algorithm-tagged
  signatures are a design ([PQ2](../plans/post-quantum.md#pq2), [crypto agility](../design/crypto-agility.md)); a mode
  that refuses a classical-only peer, and a count of hybrid and classical sessions; anti-entropy entries are not authenticated; another member's key history stays
  writable under the writer's own signature unless identity proofs are required, though no key is trusted for being in it; a holder of the fleet CA key can
  mint any identity ([what-is-proven § the compromised CA key](../operations/what-is-proven.md#recovery-from-compromised-fleet-ca-key)).
- **Evidence:** the ledger rows
  [KV writes are signed under their own domain](../operations/what-is-proven.md#kv-writes-signed-under-their-own),
  [a TLS node refuses unsigned KV frames](../operations/what-is-proven.md#tls-node-refuses-unsigned-kv-frames) and
  [a revoked key stops verifying](../operations/what-is-proven.md#key-node-has-revoked-stops-verifying).

## Go deeper

- **Guide:** [09 § Enabling transport security](../guide/09-security.md#enabling-transport-security) and
  [§ Wire-level KV signing](../guide/09-security.md#wire-level-kv-signing).
- **Runbook:** [cert rotation](../operations/cert-rotation.md) (rotate, revoke, remove a member, issue off-node).
- **Design:** [`identity-authentication.md`](../design/identity-authentication.md).
- **Code:** [`mycelium-core/src/tls.rs`](../../mycelium-core/src/tls.rs) (certificates, the handshake's verifiers),
  [`mycelium-core/src/tls/provider.rs`](../../mycelium-core/src/tls/provider.rs) (the provider and its key exchange) and
  the `Data` and `SignedData` arms of `handle_connection` in
  [`mycelium-core/src/connection.rs`](../../mycelium-core/src/connection.rs).
