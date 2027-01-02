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
  profile guarantee stands on, and a node refuses to start without it there.
- **Not when** every node is on one machine and that machine is trusted: on loopback a node starts without it and says so
  in one line.
- **Not when** you expect it to authenticate anti-entropy: a state reply's entries carry no author and are applied
  by last-writer-wins ([what-is-proven § anti-entropy](../operations/what-is-proven.md#anti-entropy-entries-authenticated)).

## Turn it on

`tls` is a default feature of `mycelium`, and the published node has it; a build with `default-features = false`, and
`mycelium-core`, name it. Set the table. `mycelium init <dir> --template lan-fleet` writes a fleet of the published node
with a CA and a certificate for each machine; the two-domain scaffold's [`kitchen-gw.toml`](../../templates/two-domains/nodes/kitchen-gw.toml), which CI's two-domains job starts,
sets `[tls]` with a certificate issued off-node.

- [`tls`](../reference/configuration.md#tls): `auto_cert_dir` alone generates a CA and certificates for development, a fleet of its
  own; nodes meant to peer share the directory;
  `cert_pem` and `key_pem`, with only the CA's certificate in `auto_cert_dir`, take a certificate issued off-node,
  which keeps the CA key off the node
  ([node identity](node-identity.md)).
- From the environment, each setting one field and turning TLS on: `GOSSIP_TLS_AUTO_CERT_DIR`, `GOSSIP_TLS_CA_CERT_PEM`,
  `GOSSIP_TLS_CERT_PEM` and `GOSSIP_TLS_KEY_PEM`. A blank one is refused.
- [`allow_plaintext_mesh`](../reference/configuration.md#allow_plaintext_mesh) (`GOSSIP_ALLOW_PLAINTEXT_MESH`): without
  `[tls]`, a node whose mesh reaches beyond its own machine refuses to start unless this says it is meant. The mesh
  reaches beyond it when `bind_address` is not a loopback address (`127.0.0.0/8` or `::1`; `0.0.0.0` and `::` are every
  interface, so they are not), when `advertise_address` is not one, or when a bootstrap peer is not at one. Set it only where the network itself is the
  boundary: whoever reaches the gossip port is then a member.
  `a_plaintext_mesh_beyond_this_host_refuses_to_start_unless_it_is_named`, in [`src/lib_tests.rs`](../../src/lib_tests.rs).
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
  fleet CA signed, and a mesh beyond one machine does not start without it unless that is waived by name;
  [`mesh.signed_writes`](../reference/guarantee-catalogue.md#mesh.signed_writes) — an unsigned or
  bare-signed KV write frame is refused. No setting changes that: with `[tls]` a node refuses every unsigned write that is
  gossiped to it, without it none, and a node whose file names
  the removed `kv_require_signed_frames` does not start
  (`a_removed_setting_is_refused_by_name_from_the_file_and_from_the_environment`, [`mycelium-core/src/config.rs`](../../mycelium-core/src/config.rs)).
- **A node with `[tls]` and one that runs in the open mode are no members to each other**, whichever dials. The one that is
  dialled closes the connection and says in its log, once a minute, which of the two lacks `[tls]` and what mends it
  (`a_node_with_tls_and_one_without_say_so_of_each_other`).
- **The addresses are read at the start.** A plaintext node on loopback that is taken outward afterwards, by a program that connects it to a peer elsewhere or by
  another process of the same machine that tells it of one, is not refused. Give every node of a machine the same setting.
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
