# Client certificates for services

## What it is

The fleet CA can issue a **service**, such as an SDK agent or a supervisor process, a certificate of its own. The
certificate names `mycelium-client://{issuer}/{name}` for the [gateway principal](../guide/00-concepts.md#gateway-caller)
`token:{issuer}/{name}`. A service's key never joins the mesh, because both mesh verifiers refuse the scheme. A
service's key is retired by issuing the same principal a newer certificate, which **supersedes** the older key at
every node that reads it.

## When to use it, and when not

- **Use it when** a service acting through a gateway needs a key that the fleet CA vouches for, with an issuer the
  fleet fixes (`gateway_identity_issuer`).
- **Use it to sign a call:** the service signs each `tools/call` or A2A send with that key, and the provider checks
  that the call is the one signed and the key is the principal's current one.
- **Use it to hold a grant:** the service asks for one at `POST /gateway/grants/request` and proves possession with
  that key ([grants](grants.md)).
- **Not when** the caller is a node's own agent: a node signs with its identity key, and its grants are held by the
  node ([grants](grants.md)).

## Turn it on

- `mycelium tls issue --ca-dir <dir> --client <name> --issuer <issuer> --out <dir>`, on the host that holds the
  fleet CA's key ([`tls_issue_client`](../../src/main.rs)). The issuer is the fleet's
  [`gateway_identity_issuer`](../reference/configuration.md#gateway_identity_issuer), which must be set explicitly
  to 1–128 of `A-Z a-z 0-9 . _ -`: its default, the node id, holds a `:` and is refused as a client issuer. Issuing
  over an existing key file needs `--force`. Beside the key it writes `client-<issuer>-<name>.json`, which is public: the
  principal and the fleet's id, for a client that signs its calls. `--format json` prints the principal, the two paths and the
  certificate's SPKI SHA-256, never the key ([`mycelium.tls/1`](../reference/cli-json.md#mycelium-tls----format-json--myceliumtls1)).
- [`tls`](../reference/configuration.md#tls): a node judges a client certificate against its CA anchor, so it needs
  `[tls]`.
- [`persistence`](../reference/configuration.md#persistence): keeps a supersession across a restart.
- `POST /gateway/identity/client-cert`, under `identity:write`, in a build with `compliance`
  ([`gw_identity_client_cert`](../../src/agent/http/compliance.rs)). It publishes the certificate as
  `sys/client-cert/{principal-hex}/{key-hex}` ([`CLIENT_CERT_PREFIX`](../../src/agent/client_cert.rs)). It publishes
  only certificates for its own `gateway_identity_issuer`, and its audit record names the bearer who published.
- Sign each call with a `ClientSigner` (Rust [`ClientSigner`](../../src/agent/client_sig.rs), Python
  `mycelium.ClientSigner`, TypeScript `ClientSigner`), **made from the key and the `client-<issuer>-<name>.json` beside it**
  (`from_client_file`, `fromClientFile`): the client signs for the fleet that file names. Never take the id from a gateway, which
  could name another fleet. Send what it returns as `params._meta.cs` and
  `params._meta.cn`. A signed call needs the gateway's `gateway_identity_issuer` set, or the door refuses it
  (`gateway_identity_issuer_unset`). Python needs `pip install 'mycelium-py[sign]'`.
- From the SDKs, give the clients the signer and they sign every call: Python `McpClient(url, signer=…)` and
  `A2aClient(url, signer=…)`, TypeScript `new McpClient(url, { signer })` and `new A2aClient(url, { signer })`.
  `McpClient.call_tool` / `callTool` sends a `tools/call` to `/mcp`; `A2aClient`'s `send` and `stream` sign over the
  skill and `{"text": message}`. A grant the service holds is asked for with `request_grant` / `requestGrant`, read
  with `grant_status` / `grantStatus` (or waited for with `wait_for_grant` / `waitForGrant`), and presented with
  `call_tool(…, grant=…)` / `callTool(…, { grant })`, which proves possession with the same key
  (`ClientSigner.prove_possession` / `provePossession`, for the signer's fleet, over the grant's canonical bytes — the vector
  `tests/fixtures/possession/vector.json`, checked in Rust, jest and pytest; the proof binds the gateway's mandate
  digest, TypeScript `mandateArgumentsDigest`: RFC 8785, the digest the signature binds too)
  ([`mcp.py`](../../mycelium-py/src/mycelium/mcp.py), [`mcp.ts`](../../mycelium-ts/src/mcp.ts)).
- `the_mcp_door_carries_a_client_signature_refuses_an_unsigned_one_and_needs_an_issuer`, in
  [`src/agent/client_sig_tests.rs`](../../src/agent/client_sig_tests.rs), runs a signed call through `/mcp`.
- `the_client_cert_door_is_identity_write_and_publishes_what_it_judged`, in
  [`src/agent/client_cert_tests.rs`](../../src/agent/client_cert_tests.rs), runs the door.

## See it work

[`examples/eve_weather/run_client_grant.mjs`](../../examples/eve_weather/run_client_grant.mjs) runs a service end to
end on three nodes, the gateway the `mycelium` binary with `[authority]`. It issues and publishes the service's
certificate, asks for a grant on Eve's weather tool, has the treasurer issue it with a decision signed under its own certificate, calls under it through `McpClient`
with a `ClientSigner`, restarts the gateway and calls under a second grant, revokes a third, and supersedes the key.
The [example index](../../examples/README.md#the-capability-matrix) lists its tool's provider,
[`eve_fleet_node`](../../examples/README.md#the-capability-matrix) ([`examples/eve_fleet_node.rs`](../../examples/eve_fleet_node.rs)). It ends with
`CLIENT GRANT OK` (CI's `eve-fleet` job; the release builds' run is on
[the ledger](../operations/what-is-proven.md#client-grant-three-node-fleet)).

`a_client_certificate_is_refused_at_the_mesh_both_ways`, in
[`mycelium-core/src/tls.rs`](../../mycelium-core/src/tls.rs), issues a client certificate and drives a handshake each
way. `a_newer_certificate_supersedes_the_older_key_and_an_overwrite_cannot_lower_it`, in
[`src/agent/client_cert_tests.rs`](../../src/agent/client_cert_tests.rs), retires a key by re-issue.

## What it guarantees, and what it does not

- **At the mesh:** a certificate naming `mycelium-client://` is refused by the accept side and by a dialling node.
  A node certificate, including a pre-row-Q one that names no node, is still admitted. Measured against the
  binary on the [ledger](../operations/what-is-proven.md#client-certificate-refused-at-mesh).
- **Which key is current:** a record counts only if the fleet CA issued it, it names exactly the principal and key its
  path names, and it was not issued later than the wall clock plus the skew bound. A record's KV write time never
  counts. Per principal the node keeps the key the CA **first** certified last, of those it has read, and only that key is
  current; a certificate made again for an older key does not bring it back. A later
  overwrite or tombstone of the newer record cannot bring the older key back.
- **Across a restart:** under `[persistence]` the newest issuance is journaled, within a budget of 64 journal records
  per principal and 65,536 in all. A node that only reads records spends one record per supersession, so about 64.
  The gateway that publishes them spends two (the new mark and the record it republishes), so about 32. A principal past the budget keeps its newest mark only in this process. Without
  `[persistence]`, a restart forgets the mark until the newer record is read again.
- **A node that never read the newer record** (#810's review): the mark is the newest issuance *this node* has
  read. Persistence keeps a mark a node once held; it gives none to a node that joins late, with `[persistence]` or
  without, while the newer record is absent from its view — a member wrote the older, genuine record back, and the
  gateway that published the newer one is gone or lost the race. To that node the older key is current.
  - What its holder gets: a superseded service key signs calls and proves possession as that principal; the holder
    of a superseded [consent key](consent-certificates.md) can approve, refuse and revoke grants as that principal,
    within policy.
  - What it needs: the old private key, the newer record absent from that node's view, and a gateway that joined
    after, or lost its persistence directory.
  - It ends when the newer certificate is read there. For a consent principal an operator can stop it meanwhile by
    removing or renaming its `gateway_consent_principals` entry at that gateway.
- **Under a change of roots** (plan row I2, PR 2a; #768's M4): a mark keeps the certificate that raised it, journaled
  as `RaisedWithCert`, and the key at it is current only while that certificate verifies against the node's roots. A
  client whose key was not re-issued under a successor reads `Unknown` after the narrow — it is no grant holder and
  its key is withdrawn from the external-issuer set — on a long-running node and, under `[persistence]`, a restarted
  one. A mark from an older `Raised` entry holds as before until the first change of roots.
- **Two certificates in one millisecond:** the greater key wins.
- **A signed call:** the provider checks the signature at its receive boundary, before any cache. The key must be the
  principal's current one, so a superseded or unknown key is refused. The signature must
  cover this call's operation, resource and arguments, and have been made for this fleet (`client_signature_invalid`; one that says it
  is for another is `client_signature_wrong_fleet`, and one whose `f` is no fleet's id, or that is in no
  [envelope](../reference/signatures.md#what-a-client-and-a-supervisor-sign), `client_signature_malformed`; a `cs` with no `f` is not
  read, `request_malformed`). The issue time must be inside
  the caller envelope's freshness window. Each `cn` is admitted once per process: a replay is dropped unanswered, a
  reordered pair is admitted, and two processes under one certificate never collide. A kind whose call the provider
  cannot read refuses a signature (`client_signature_unbound`); `tools/call` and `skill.invoke` bind.
- **One signature, every provider of the tool.** The signature names the resource before `@`, not the provider the
  gateway resolved, and each provider keeps its own `cn` window. So one signed call presented to N providers of the
  same tool runs once at each. Binding the provider would need the client to know which one the gateway will pick, and
  it does not.
- **The `cn` window is in memory.** A provider that restarts forgets it, so a call captured before the restart can
  replay once after it, inside the freshness window.
- **Refusals:** `client_key_unknown` means this node has not read the key's certificate yet and is worth retrying (under
  a grant too, which the gateway gives back);
  `client_key_superseded` is final. More than 1,024 processes signing under one key inside the window are answered
  `client_instances_exhausted`. The arguments' digest is RFC 8785 (JCS), the same in Rust, Python and TypeScript.
- **Large numbers go as strings.** Any number whose magnitude is 2^53 or more, float or not (e.g. `6.022e23`), is
  refused: send it as a string. RFC 8785 writes such a number as the nearest double, so the signature could not tell
  it from its neighbour. The rule covers floats because JavaScript cannot tell `1e16` from `10000000000000000`: every
  double of that magnitude is an integer. Every signer refuses such arguments, and the provider refuses the call
  (`client_signature_unsafe_integer`).
- **An unsigned call** from a principal with a certificate on record is refused `client_signature_required`, at the
  `/mcp` and both `/a2a` doors before the preflight (so a grant it presents is not spent), and again at the provider's
  receive boundary for an `mcp.invoke` or `skill.invoke`, so a gateway that leaves `cs`/`cn` out
  cannot get it run. A relay cannot take them out: the gateway's signature covers them, and their absence. Each refusal is counted
  (`gateway_actions_unsigned_refused` by kind, `provider_actions_unsigned_refused` on `/stats`; the window's
  `gateway_actions_unsigned` and `provider_actions_unsigned` read 0). Counted and served from 2.40.0 until
  identity-and-lifecycle §9 O3 ([`deprecations.md` §242](../guide/deprecations.md)). A principal with no certificate on
  record calls unsigned as before. The LLM doors refuse a signature (`client_signature_unbound`).
- **The gateway checks the signature before it claims a grant's use.** At `/mcp` and both `/a2a` doors the gateway
  checks, before its preflight runs:
  - `cs` over the call's binding;
  - the key's standing;
  - the issue time on the provider's window (`stale`).

  So a call refused there leaves a grant it presents unspent
  (`a_signed_call_presenting_a_client_grant_runs_at_mcp`, `both_a2a_doors_carry_a_client_signature_and_the_skill_sees_it`,
  `the_door_refuses_a_stale_an_unsafe_and_an_unverifiable_signature_by_name`). It does not check `cn`: the replay
  window is the provider's, which checks everything again.
- **At `/mcp`, a grant the provider refused before running is given back.** The gateway's fold of client certificates
  can lead the provider's. When the provider node answers `client_key_*`, `client_signature_*`, `stale` or
  `unknown_signer`, nothing ran: its tool serve loop refused the call before the handler, answering `-32022` with the
  reason in `data.reason`. The gateway then releases its use — in its own journal, and by a signed release over its
  `…/used/{door}` marker (a tombstone before critique plan row CR2; `deprecations.md` §106) — and its claim, so
  `client_key_unknown`, and a provider's `unknown_signer` for a gateway key it has not learned yet, are retriable under
  the same grant (`a_grant_the_provider_refused_before_running_is_given_back`,
  `a_provider_that_does_not_yet_trust_the_gateway_gives_the_grant_back`).
  - **Only the node authors such a refusal.** A native tool's answer is wrapped in `result` or answered `-32603`. A
    bridged MCP server's reply in the node's refusal shape is rewritten into an ordinary tool error, `-32000`
    (`a_bridged_tool_answering_like_a_refusal_after_running_leaves_the_grant_spent`). A tool that ran its effect cannot
    have its grant given back.
  - **Trust:** the release trusts the provider node itself. A node that ran the call and answered a refusal could have
    it run twice, as a node able to run calls at will could anyway.
  - **What stays spent:** a tool's own error, a timeout, and any other answer.
  - **History limits:** a released grant's call stays counted against its history, as an attempt the permit admitted.
  - **At `/a2a` a provider's refusal spends the grant.** A skill answers with raw output, which the node does not
    author, so the A2A doors give nothing back. A grant is only ever for a tool call, so the case does not arise there
    today.
- **Refusal reasons reach the caller.** At `/mcp` a provider's caller-context refusal is `-32022` with the reason in
  `data.reason`. At `/a2a` it is a JSON-RPC error naming the reason, or a failed task on a stream. The evidence journal
  records it `failed`, not `completed` (`a_providers_refusal_reaches_an_mcp_client_as_json_rpc_with_its_reason`,
  `a_providers_refusal_is_a_failed_task_at_both_a2a_doors_and_on_the_record`). A skill's reply is its raw output, so a
  skill whose output is exactly `{"error": "…", "reason": "…"}` is read as refused.
- **A gateway with no identity.** A build with `tls` and no `[tls]` holds no CA anchor, so it judges no client key: a
  signed call is refused `client_signature_unverifiable`.
- **A name holding `@`.** The signed message binds the bare resource whole, `tool:weather@v2`, in all three languages
  (the cs vector's `at_case`). The provider reads the tool or skill from the envelope's claim up to its last `@`, so
  such a name binds and is not confused with another.
- **A call in flight when a peer's process ends times out**, and has spent the grant it presents: whether it ran is unknown,
  so it is not sent again. A call made once the peer is back is answered; it does not wait out the reconnect backoff
  ([signal mesh](signal-mesh.md)).
- **A possession proof that does not verify is `WrongHolder`**, whether the key is wrong or the proof binds other
  arguments: the gateway sees only the proof. The digest it binds is RFC 8785 in every language since
  identity-and-lifecycle I3, so a float in exponent form no longer makes an honest proof fail.
- **Reserved name:** no client certificate may be named `legacy`, the legacy token's principal.
- **Ordering is the issuing host's.** Each certificate says when its key was first certified, from the clock of the host that ran
  `mycelium tls issue` and its [issue list](../operations/cert-rotation.md#the-issue-list): a new key is always dated after the
  ones the list has for the name, and an issue is refused when the clock is more than five minutes behind the list. With the list
  lost and the clock behind, a certificate can order below the one it replaces, and the door refuses it as superseded. A
  certificate that does not say when it was issued or its key first certified, as other PKI tooling's do not, is refused by
  name.
- **Republished by its publisher.** The gateway that published a record writes it again when it is missing or
  overwritten, so a node that joins later, or restarts without `[persistence]`, still reads the newer certificate.
  Under `[persistence]` the publisher keeps its records across its own restart. A record whose publishing gateway
  is gone for good, and which every remaining node has lost, is not restored. It leaves alone a certificate for the
  same key that the CA issued at or after its own, and journals a record only when it changes, within the budget.
- **Cost:** a refresh scans the records once and checks each certificate's chain once while it is cached (4,096
  certificates). Past that many crafted certificates the cache churns and every chain is checked again. The refresh
  runs in the identity watcher's loop, so a large one delays the revocation fold; moving it off is a follow-up.
- **Not refused:** an unsigned call from a principal with no certificate on record (an `oidc:` user, the legacy token,
  a named token that never published one). And a certificate holder's action through a door that does not read `cs`,
  served unsigned and uncounted:
  - the LLM doors, which bind no client signature and refuse one (`client_signature_unbound`);
  - `/gateway/federation/call`, which calls the partner with `call_as` and no client signature (the partner holds no
    certificate for the principal);
  - the cancel doors (`notifications/cancelled`, `tasks/cancel`) and the grant request door, which sign nothing;
  - the KV, signal and raw RPC routes (`/gateway/rpc/call`, `/gateway/scatter`, `/gateway/overlay/emit_reliable`,
    `/gateway/mailbox/deliver`, `/gateway/shard/emit`, which refuse the two invoke kinds) and a companion route calling
    `gateway_preflight`;
  - and every other gateway route, none of which reads `cs`: among them the overlay, govern and consensus routes
    (lock, elect, `cross_group_propose`), `/gateway/schedules/*`, `/gateway/mcp/provide`, `/gateway/rpc/serve` and
    `/gateway/rpc/respond`, `/gateway/prompts`, `/gateway/capability/*`, and the companions' routers (tuple-space,
    blackboard).
- **"On record" is the principal's mark, which only rises.** Enrolment is one-way: once a node has read a
  principal's certificate it must sign there for good, and deleting the record does not change that, so publish a
  certificate only for a principal that will sign. A node without `[persistence]` that restarts while the record is
  hidden serves the principal unsigned, uncounted, until anti-entropy brings the record back. After a CA narrowing, a
  client not re-issued has a mark and no current key: it can neither sign nor call unsigned.

## Go deeper

- **Plan:** [identity and lifecycle § I1](../plans/identity-and-lifecycle.md#i1--client-certificates-for-services-d1-d1).
- **Related:** [node identity, proofs and revocation](node-identity.md), [the HTTP gateway](http-gateway.md),
  [gateway caller identity](gateway-caller-identity.md).
- **Code:** `refuse_if_client`, `client_identity` and `issue_client_cert` in
  [`mycelium-core/src/tls.rs`](../../mycelium-core/src/tls.rs); the fold in
  [`src/agent/client_cert.rs`](../../src/agent/client_cert.rs); the signature in
  [`src/agent/client_sig.rs`](../../src/agent/client_sig.rs) and its vector in `tests/fixtures/cs/vector.json`; the
  SDKs' clients in [`mycelium-py/src/mycelium/mcp.py`](../../mycelium-py/src/mycelium/mcp.py) and
  [`mycelium-ts/src/mcp.ts`](../../mycelium-ts/src/mcp.ts), the possession proof beside the signer, its vector in
  `tests/fixtures/possession/vector.json`.
