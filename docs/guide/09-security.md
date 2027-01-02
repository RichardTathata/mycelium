# 09 — Security: mTLS, Ed25519, signed KV, and the audit trail

## Concept

Mycelium's security model has three layers that compose independently:

1. **Transport security** — mTLS on every gossip TCP connection, required beyond one machine
2. **Node identity** — a key pair per node, and a certificate from the fleet's CA that names the node; the certificate is gossiped
3. **Data integrity** — Ed25519-signed KV writes at the wire level (v10+)

Together these properties form something that most distributed systems lack: a
cryptographically verifiable, causally-ordered audit trail that is replicated to
every node by the gossip substrate itself. No separate logging service. No
central log aggregator. The mesh is the audit store.

```mermaid
graph LR
    subgraph "Node A (tls feature)"
        KP["Ed25519 keypair<br/>kept on disk"]
        ID["sys/identity-cert/A/…<br/>A's certificate, signed by the CA<br/>gossiped to all peers"]
        SIGN["WireMessage::SignedData<br/>a write, signed by its writer"]
    end

    subgraph "Node B"
        VK["check A's certificate<br/>→ verifying key"]
        VER["verify signature<br/>→ accept or reject"]
        HLC["HLC observe(ts_A)<br/>causal order maintained"]
    end

    KP --> SIGN
    KP --> ID
    ID -->|gossip| VK
    SIGN -->|SignedData frame| VER
    VK --> VER
    VER --> HLC
```

**What the clock does, and what it does not.** Of two writes to one key the later one counts. A node's clock follows the times it
receives, so what it writes after seeing a value is later than that value, also where the clocks of two machines differ a little.
That orders honest writes. **Against a false time it protects in part:** an entry dated more than twice `max_clock_drift_ms` ahead, ten minutes by
default, is applied by no node, whoever sent it, and is counted as `kv_stamps_refused` on `/stats`. An entry less far ahead is applied. So a
member can hold any key against its owner for as long as it goes on writing it, and for ten minutes after
([what is proven](../operations/what-is-proven.md#far-future-stamp-holds-its-key)). Who may write a key at all is another question:
any member may.

**Audit trail.** Every SkillRunner invocation writes an audit record. Under the
`compliance` feature this is a signed, hash-chained record at
`sys/audit/{node}/{seq}` (see *The audit trail in practice* below); without it,
a plain time-keyed record at `audit/{ts}/{node}`. The `compliance` record is:
- HLC-timestamped (causally ordered)
- Ed25519-signed by the invoking node
- Hash-chained to its predecessor in that node's stream (tamper-evident)
- Replicated to every mesh node via gossip within seconds

This means audit records are distributed, tamper-evident, and available on
any node without querying a central service — directly relevant to HIPAA
§164.312(b) (Audit Controls) and SOC 2 CC7.2 (anomaly detection).

---

## Enabling transport security

The `tls` feature is a default one. Without it in the build, or without `[tls]` in the configuration, a node starts only
where its mesh stays on one machine: it listens on loopback and every bootstrap peer is there. Elsewhere it refuses, unless
`allow_plaintext_mesh = true` says that the network itself is the boundary. `mycelium init <dir> --template lan-fleet`
writes a fleet with its CA and certificates.

Configure TLS in `GossipConfig`, in the `[tls]` table of a file, or with `GOSSIP_TLS_AUTO_CERT_DIR`,
`GOSSIP_TLS_CA_CERT_PEM`, `GOSSIP_TLS_CERT_PEM` and `GOSSIP_TLS_KEY_PEM`:

```rust
use mycelium::{GossipConfig, TlsConfig};

let mut cfg = GossipConfig::default();
cfg.tls = Some(TlsConfig::default());
// TlsConfig::default() makes the node's key at the first start and keeps it in `./mycelium-tls/` (`auto_cert_dir`).
// To start from a certificate issued off-node (the CA key stays with the issuer —
// `mycelium tls issue`, `mycelium::issue_node_cert`), set cert_pem + key_pem; auto_cert_dir
// must then hold ca-cert.pem, and the node never mints. With only auto_cert_dir, the node
// re-signs its certificate at every start with the CA key, which must be on the node.
let mut tls = TlsConfig::default(); // `#[non_exhaustive]`: default() plus assignment (deprecations §109)
tls.key_pem  = Some(PathBuf::from("/etc/mycelium/node.key"));
tls.cert_pem = Some(PathBuf::from("/etc/mycelium/node.crt"));
cfg.tls = Some(tls);
```

**Which fleet a node is of** is its CA's to say. `mycelium tls ca` makes a CA with the fleet's id in its certificate, the
hash of the CA's own two keys, and `agent.fleet_id()` returns it. A development node makes such a CA for itself. A CA made by a
2.x release, or with another tool, is refused at start; two fleets' nodes refuse each other by name
([cert rotation § The fleet, its CA and its id](../operations/cert-rotation.md#the-fleet-its-ca-and-its-id)).

**Which posture the first snippet sets up.** `TlsConfig::default()` is the **development posture**: the fleet CA's
private key (`ca-key.pem`) sits in every node's `auto_cert_dir`, so one compromised host can mint a certificate for
every node in the fleet, and key revocation cannot recover a stolen identity. A node in that posture logs a warning at
start naming this, unless it runs `profile = "dev"`, which accepts it. The second snippet, a certificate issued on a
separate CA host, is the **production posture** (`id.ca_key_off_node`; [cert-rotation.md](../operations/cert-rotation.md)).

All gossip TCP connections between nodes now require mutual TLS. A node
without a valid certificate cannot join the mesh.

**Key exchange.** Every TLS configuration Mycelium builds (the mesh, the gateway, the bulk fetch, the federation edge)
is built on one explicit provider, `mycelium_core::tls::crypto_provider()` — rustls's aws-lc-rs provider with the
hybrid group `X25519MLKEM768` (X25519 + ML-KEM-768) offered first — not the process default, so a provider your
application installs for its own clients does not change what the node offers its peers. Two nodes of this release
negotiate the hybrid group; a classical-only peer connects on X25519. This is post-quantum *confidentiality in
transit* for the sessions that negotiate it: a recording of their traffic cannot later be decrypted through the key
exchange. Signatures are another matter. What is checked as it arrives (the handshake, writes, messages, calls, role claims) is signed with
Ed25519. What must hold for years is signed with a pair, Ed25519 and ML-DSA-65: the CA's endorsement of a node's keys, the end of a key,
the removal of a member, a capability policy, an audit checkpoint, and a catalogue entry with its acceptance
([which record has which](../reference/signatures.md#the-registry-of-domains)). A single audit record is signed with Ed25519 alone.

---

## Node identity

At startup, a node with `[tls]` publishes its certificate, which the fleet CA signed and which names the node, with the CA's
endorsement of the node's second key:

```
sys/identity-cert/{node_id}/{key as hex}   →   the certificate, and the CA's endorsement
```

It hands it to each peer it connects to and gossips it to the rest. A peer trusts the key for this node because of that record and
nothing else: any member can write any key, but only the CA can make a certificate and endorse it.

```rust
// The keys this node trusts for another, revoked ones left out
let keys = agent.trusted_identity_keys(&target_node_id);
```

Never read `sys/identity/{node}` for it. That record holds a node's key history, and any member can write it.

The same keypair signs every consensus message (`SignedConsensusMsg` in
`src/consensus.rs`), in the [signing envelope](../reference/signatures.md) as `consensus/message` of the node's fleet. So a
vote cannot be forged by a node that doesn't hold the private key, and one made in another fleet does not count here, even
from a node with the same key and address. It does not stop a replay within the fleet: a member can send a genuine message
again.

---

## Wire-level KV signing

When a node that holds a `tls` identity writes a KV entry, the wire message
includes:

```
SignedData {
    update:    GossipUpdate,           // the key, the value, its time, and the writer
    signer:    u64,                    // which node signed: it must be the writer
    signature: ([u8; 32], [u8; 32]),   // Ed25519, over everything in `update` that does not change on the way
}
```

A receiving node checks the signature with the writer's key, which it knows from the writer's certificate (above). A write with a bad
signature, or from a writer whose certificate it does not hold, is not applied, and the log says so. The value can still come later, when the nodes
compare their stores, and then no signature is checked.

**What the signature does not say.** It says who sent the write, and not that this node may write this key: any member can write any
ordinary key. And it covers a write while it travels. Nodes also compare their stores and fill the gaps, and what comes that way carries
no author and no signature ([the threat model](../threat-model.md#boundary-a--a-single-compromised-node)). So a record that something
important rests on is signed in itself, and checked when it is read.

Without the `tls` feature no write is signed and none is checked.

---

## Role-based access control (`compliance` feature)

The `compliance` feature (`= ["gateway", "tls"]`) adds RBAC on top of the node
identity. Four pieces, all obeying Mycelium's *detection-not-prevention*
posture — access control is enforced where a resource is **served**, never by
teaching the gossip store a higher-layer rule.

**1. Signed node roles.** A node advertises its roles and a data-classification
clearance as an Ed25519-signed claim:

```rust
// node A, started with cfg.tls = Some(..)
agent.advertise_roles(["admin".into(), "orchestrator".into()], /* clearance L3 */ 3)?;
```

This writes a `SignedRoleClaim` to `sys/role/A`. Any other node reads it back
**verified**:

```rust
match agent.roles_of(&node_a) {
    Some(claim) if claim.has_role("admin") && claim.clearance_at_least(3) => { /* trust */ }
    _ => { /* forged, unsigned, or absent — treat as no roles */ }
}
```

`roles_of` returns `Some` only when the claim is signed with a key that `A`'s certificate names. Another node cannot give `A` a role: what it
writes to `sys/role/A` reads back as `None`.

<a id="a-role-is-self-declared"></a>**A node gives itself its roles, and nobody else confirms them:** a member in the wrong hands has every role
it wants. A role sorts honest nodes; it does not keep a bad one out. Where that matters, ask for a [mandate](21-mandates.md), which somebody
else has to sign.

**2. Provider-side capability authorization.** A capability declares an
`authorized_callers` allowlist; the provider enforces it when it serves:

```rust
// inside a provider's rpc_rx serve loop
match agent.request_authorized(&req, &authorized_callers) {
    Ok(true)  => { /* serve */ }
    Ok(false) => { /* deny — the principal is not listed */ }
    Err(e)    => { /* deny — a forged or unsigned gateway caller context; never fall back to the node */ }
}
```

Empty allowlist = open. A direct in-mesh call is admitted if its sender
is listed by NodeId or holds a listed role. Under `[tls]` the sender is proven before that: [whose call it is](#whose-call-it-is). A call a **gateway** dispatched for an
HTTP/SDK client carries a node-attested `GatewayCaller` (v3 item 7) and is judged by the
*client's principal* — issuer-qualified: `oidc:{issuer}/{subject}`, `token:{issuer}/#{i}`,
`token:{issuer}/legacy`, `token:{issuer}/{name}` for a named token, or `anonymous`
(`src/agent/gateway_caller.rs`; the issuer is `gateway_identity_issuer`, default this node's id) — so
listing the gateway node admits none of its clients (that was the confused deputy the
`/mcp` finding exposed). `caller_authorized(req.sender(), …)` still exists for direct calls;
`request_authorized` is the one to use anywhere a gateway can reach. SkillRunner wires
this in automatically from the `[policy] authorized_callers` field of a `.skill.toml`;
`docs/operations/rbac.md` §7 has the refusals.

<a id="whose-call-it-is"></a>**Whose call it is, under `[tls]`.** A provider takes a call for its sender's act in two cases, and refuses every other, counted in `/stats`
`calls_refused_by_caller` as `sender_not_shown`, or `missing` for bytes that do not say they are a call:

| The call | What shows the sender |
|---|---|
| came on a connection the sender made | the certificate of that connection names the node, and its key still counts at that moment: not ended, and the node not removed |
| came another way, or from a node that serves HTTP | the sender's signature over the call, for this provider and its process |

A node signs its own call only when that is needed: a call that has to go by other nodes is signed when it turns to them. `rpc_call` and everything built on it do this by themselves.
A provider takes a call once, whether it comes signed or not. So it refuses one dated ahead of its clock by more than `max_clock_drift_ms` (`stale`: set the clocks right), and drops one that waited unread
while its sender made 65,536 others to it.
**The first call after a node has joined, or has changed its key,** can reach a provider that does not know the key yet. The provider refuses it, and the caller sends it again with its
certificate record in the call, at most five times within 3.1 seconds: as a rule the second copy gets through, a tenth of a second later. Give such a call a timeout of two seconds or more. A call
whose payload fills the frame, within 64 KiB of 10 MiB, has no room for the record: it is refused until the provider has it by gossip, and the caller's log says so.
A request built by hand as a signal is refused under `[tls]`, since a gateway's client can have its gateway send one, and a hosted component its node.
**Not proven:** who wrote an **answer**: a node that passes it on can change it or make one up, a refusal
too, and the call still does not run twice; the sender of a signal that is no
call, and the sender a [mailbox event](cookbook.md#actorevent-mailboxes) names. Without `[tls]` no sender is proven.

**3. OAuth2 scope gateway ACLs.** Map bearer tokens to `resource:verb` scopes;
each `/gateway/**` route requires one (deny-by-default → `admin`):

```rust
cfg.gateway_scoped_tokens = vec![
    GatewayToken::new("rw", vec!["kv:read".into(), "kv:write".into()]),
    GatewayToken::new("ro", vec!["kv:read".into()]),
];
```

`POST /gateway/kv` with the `ro` token → `403 {"required_scope":"kv:write"}`;
with `rw` → admitted. The legacy `gateway_auth_token` maps to `["*"]`. The public
edge (`/health`, `/ready`, `/stats`, `/metrics`, descriptor, and the nonce-capability
`/bulk/{id}`) is never scope-gated. Everything else is — including the node-level `/mcp`
(`mcp:invoke`), `/signals/{kind}` (`mesh:read`) and `/consensus/{slot}` (`consensus:read`),
gated since 2026-09-05; before that they answered without a bearer.

**Serving is not calling (2.15.0).** Registering to *serve* an RPC kind (`GET /gateway/rpc/serve/{kind}`,
`/gateway/rpc/respond`) needs the scope **`mesh:serve`**; a `mesh:read`/`mesh:write` token is admitted
there for one release with a warning; **since 2.18.2 it is refused** — `403 {"required_scope":
"mesh:serve"}` — so reissue every serving client's token with `mesh:serve`. And the raw routes (`rpc/call`, `scatter`,
`signal/emit`, `mailbox/deliver`, `shard/emit`, `overlay/emit_reliable`) answer **`403 {"error":
"protected_kind"}`** for `mcp.invoke`, `skill.invoke` and `llm.invoke` (plus anything in
`protected_rpc_kinds` / `GOSSIP_PROTECTED_RPC_KINDS`): those kinds go through `/mcp`, `/a2a` or
`/gateway/llm`, where the evaluator and mandate checks run. The two signal streams (`/signals/{kind}`,
`/gateway/signal/sse/{kind}`) answer the same `403` for a protected kind since 2.32.0 — a `mesh:read`
token cannot observe protected work, which would be every such request's frame, mandate included. The same `403`
answers **the substrate's own kinds** at every door that takes a kind — `consensus.propose`, `consensus.vote`,
`consensus.commit`, `consensus.nack`, `sys.explain`, `sys.replica-sync.v1`, `sys.call-cancel.v1`, `sys.process-ask.v1`, `sys.process-is.v1`, `sys.call-busy.v1`, `sys.call-refused.v1`, `invoke.bulk`, and anything starting
`consensus.` or `sys.` — the RPC reply kinds (`rpc.result`, `bulk.result`) on the send routes, and a hosted
capability's `cap.invoke/…` on the streams and the send routes, whose door is `/mcp`
([deprecations.md §103](deprecations.md)). A tap on `consensus.propose` read every proposed value in scope; an
emitted `consensus.commit` was written as a decision on a mesh without `[tls]`; an emitted `rpc.result` answered
a call in its provider's place; a tapped `invoke.bulk` ticket fetched a bulk payload; `rpc/call` invoked a
component without `mcp:invoke`. Name your own kinds outside `sys.` and
`consensus.`. A Dev who hits either learns why here
rather than from the operator runbook ([rbac.md §2](../operations/rbac.md)).

**4. The `sys/` namespace tripwire** (core — on without `compliance`). A remote
write naming *this* node in a self-owned `sys/` prefix (`identity`, `load`,
`role`, `tuple`) is flagged: `warn!` + `GET /stats` → `sys_namespace_violations`.
Detection only — the write still applies per LWW.

→ Operator config, the scope vocabulary, and a verification checklist:
[`docs/operations/rbac.md`](../operations/rbac.md).

---

## The audit trail in practice (WS2)

The shape of the audit trail depends on whether the `compliance` feature is on:

| Build | Trail | Key | Signed | Hash-chained |
|---|---|---|:-:|:-:|
| **default** (no `compliance`) | plain, time-keyed | `audit/{ts_unix_nanos}/{node}` | ✗ | ✗ |
| **`compliance`** | tamper-evident | `sys/audit/{node}/{seq:016x}` | ✓ (Ed25519) | ✓ (per-node SHA-256 chain) |

Without `compliance` there is no identity key to sign with, so the plain trail
is the best available. With `compliance`, every SkillRunner invocation is sealed
into the node's signed, hash-chained stream.

### The hash chain is per-node — and that is deliberate

A single global chain across all nodes would need a sequencer to order writes —
a coordinator, which the substrate's first principle forbids. So each node keeps
its **own** chain: record `seq` is monotonic per node, and each record's
`prev_hash` is the SHA-256 `content_hash` of its predecessor in the same
stream. The cluster-wide trail is the **union of independently verifiable
streams**. Removing, reordering, or editing a record breaks verification of that
stream from the next record on. **The newest records have no next one:** when they are gone, the rest still verifies. Only somebody who
has seen them knows, which is a node that read the stream before, or the copy that an audit sink keeps outside the fleet
([audit](../operations/audit.md)).

```rust
// Seal an event (compliance feature). Returns the record's content hash —
// the stable, citable identifier.
let h = agent.audit(
    AuditAction::Invoke,
    caller.to_string(),          // the verified principal (req.sender() under tls)
    format!("{ns}/{name}"),      // the resource
    AuditOutcome::Success,
    Some(detail_json),
)?;
```

### Verifying chain integrity

Verification checks every record's signature *and* the `prev_hash` linkage *and*
sequence contiguity — not just timestamps:

```rust
// Programmatic: verify a node's whole stream.
match agent.audit_verify(&node) {
    Ok(tally) => { /* intact; tally says how many records stand on which basis */ }
    Err(e)    => { /* e names the first bad seq: BadSignature / BrokenLink / Unattested / … */ }
}

// Each record with what its standing rests on. Cite the basis with the record.
for j in agent.audit_history(&node) {
    println!("{} {}: {}", j.signed.record.seq, j.standing.basis(), j.standing.explain());
}

// An export, with the certificates the sink was given and the CA certificates it was signed under:
let signers = AuditSigners::from_certificates(&node, &ca_certs, &certificates)?;
verify_stream_from_genesis(&records, &node, &signers)?;   // signatures and links, not when
```

Or over HTTP — `GET /gateway/audit` (scope `audit:read`) returns each stream with
the `standing` of its records ([what it rests on](../operations/audit.md#3-verifying-evidence)), the chain-tip `head_hash`, and a `content_hash` per record:

```bash
curl -H 'Authorization: Bearer <audit-token>' \
     'http://NODE:PORT/gateway/audit?node=127.0.0.1:8080&limit=50'
# → { "streams": [ { "node": "...", "standing": { "attested:current_key": 48, "attested:linked_by_current_key": 2 },
#                    "conflict_from_seq": null, "explained_branches": [], "verify_error": null, "head_hash": "…",
#                    "records": [ { "seq":0, "principal":"…", "content_hash":"…" }, … ] } ] }
```

The per-record `content_hash` is the stable, citable identifier the v2 M16
self-attestation layer references.

**See it live.** To watch the trail fill rather than read about it: run the
[`community`](../../examples/community/README.md) skills cluster and invoke a skill — every invocation
writes a record, and its mgmt UI at `:9050/mgmt` shows the trail — or point the
[Ops Console](../../examples/README.md#ops-console)'s **Audit** tab at any `compliance`-built node that lists
the page's origin in `gateway_cors_origins` (it renders what each stream's records rest on, its chain-tip hash, and
records over `GET /gateway/audit`; `cargo run --example observed_fleet --features metrics,compliance` is one).
The community cluster's skill runner has no setting for that origin, so the console reads it `blocked`.

→ Operator querying, evidence verification, and retention:
[`docs/operations/audit.md`](../operations/audit.md).

---

## Credentials attached at egress

*Post-360 plan row L, 2.35.0.* A secret an outbound call needs (an LLM endpoint's API key, say)
need not sit in a unit file, a component's environment or a backend's fields. The node holds a
**credential binding** (`[[egress_credentials]]` in its config, or `GOSSIP_EGRESS_CREDENTIALS`): a
name, the one host it is for (optionally a port and a path prefix), the header form, and where to read
the value once at `start()`. A caller holds only the binding's **placeholder**,
`mycelium-credential:<name>` (`mycelium::credential_placeholder`), and puts it where the secret would
go. The node's egress gate (`EgressCredentials`, feature `gateway`) swaps in the value only on a
request to the bound host. It refuses the request before a byte is sent anywhere else, and it drops
the credential on a redirect the binding does not authorise. `[[serve]]`'s `credential = "<binding>"`
and `OpenAiBackend` with `.with_credentials(gate)` send through it.

An `[[activation]]` command reaches the gate through an **egress proxy** its stem runs for it (rows L
and M, 2.36.0). Its `[activation.confine.egress]` table names the hosts the command may reach —
`https://api.example.com`, by name, the list replaceable while the stem runs — and the bindings it may
name. The command is confined to the proxy's loopback port and started with a cleared environment (every
confined command is) that
holds the proxy's address and no secret. It sends `http://api.example.com/…` through `HTTP_PROXY` with
the placeholder in a header; the proxy checks the host and the binding, then sends the request on over
`https` through the gate, which attaches the value only where the binding authorises. An `https://` URL
the command dials itself goes through `CONNECT`, a tunnel that carries no credential, because the proxy
does not terminate TLS ([unit-file § `[activation.confine.egress]`](../reference/unit-file.md#activationconfineegress)).
Under Landlock the proxy's port is open on any address, so the guarantee `stem.activation_egress` reads
`not_configured` on Linux; under Seatbelt it reads `enforced`.

What it does not cover (guarantee `egress.credentials`, `src/agent/guarantee.rs`): a secret a component
or command reads from its own environment or files — an **unconfined** `[[activation]]` command inherits the
stem's environment and has no path to the gate (a confined one starts with a cleared environment, and a binding
it could read refuses the stem's start); a value an upstream echoes back transformed rather than as its bytes
(the egress proxy masks the bytes); a proxy the gate's client is configured with (`HTTP_PROXY` / `HTTPS_PROXY`),
which sees a plaintext or loopback request's header; a placeholder in a query string or a request body
(sent as written, not resolved); and `[[serve]]`'s `api_key` / `api_key_env`, federation, object-store
and git credentials, which keep their own paths. SkillRunner's own key is outside it too
(crown-jewel's table). The configuration, the per-request rules and the full table
of where a node reads secrets are in
[crown-jewel.md § Credentials attached at egress](../operations/crown-jewel.md).

---

## Compliance positioning

| Control | Framework | Mycelium mechanism |
|---------|-----------|-------------------|
| Audit Controls | HIPAA §164.312(b) | Skill invocations sealed into a signed, hash-chained per-node trail (`compliance`); HLC-ordered and replicated to all nodes |
| Transmission Security | HIPAA §164.312(e) | mTLS on all gossip TCP connections |
| Integrity | HIPAA §164.312(c)(1) | Hash-chained, Ed25519-signed audit records verifiable via `audit_verify` / `GET /gateway/audit` (`compliance`); gossip-replicated to all nodes |
| Authentication | HIPAA §164.312(d) | A certificate from the fleet's CA for each node, with the node's key and name |
| Anomaly Detection | SOC 2 CC7.2 | Audit trail queryable from any node; no central log aggregator |
| Change Management | SOC 2 CC6.6 | Capability advertisements version-tagged by HLC; consensus messages signed |

This is a design-level mapping. Independent audit against HIPAA or SOC 2
requires an accredited assessor — the table shows which Mycelium properties
are relevant to each control.

---

## Dev Notes

**`tls` feature scope.** mTLS protects the gossip transport between nodes. The HTTP management
gateway is plaintext **by default** — either set `GossipConfig::gateway_tls` for **native
server-side HTTPS** (so bearer tokens/JWTs aren't cleartext) or front it with a TLS-terminating
reverse proxy (nginx, Caddy). → [operations/gateway-tls.md](../operations/gateway-tls.md).

**Key persistence.** `TlsConfig::default()` **persists** the node key under `auto_cert_dir`
(`./mycelium-tls/` by default) and **reloads it on restart**, so `sys/identity/{node}` is stable and
the audit trail stays continuous — *provided that directory persists*. In an ephemeral container
without a volume, a wiped dir regenerates the identity (breaking continuity), so mount it, or point
at an explicit key:

```rust
let mut tls = TlsConfig::default();
tls.key_pem = Some(PathBuf::from("/var/lib/mycelium/node.key"));   // PEM PKCS8; None = auto under auto_cert_dir
cfg.tls = Some(tls);
```

**Compliance controls (the SOC 2 audit-gap surface, shipped 2026-07-22).** Beyond mTLS/RBAC/audit
above, the Dev-facing controls and their Ops runbooks:

| Control | Dev API / config | Runbook |
|---|---|---|
| Native gateway TLS | `GossipConfig::gateway_tls` | [gateway-tls](../operations/gateway-tls.md) |
| Audit → SIEM/WORM export | `GossipAgent::with_audit_sink` (`AuditSink`) | [audit](../operations/audit.md) |
| Audit retention (checkpoint/prune) | `audit_checkpoint` / `audit_prune_to_checkpoint` | [audit](../operations/audit.md) |
| Compromise remediation | `rotate_identity_on_compromise` · `mycelium identity revoke --stolen-since` · `POST /gateway/identity/revoke` | [cert-rotation](../operations/cert-rotation.md) |
| Authenticated identity (reject unsigned) | `require_identity_proofs` (`GOSSIP_REQUIRE_IDENTITY_PROOFS`) — **on by default** since post-360 row S, see below | [cert-rotation](../operations/cert-rotation.md) |
| Sealed identity record (keys + proof in one entry) | `sys/identity-signed/{node}` — written automatically by every TLS node | [cert-rotation](../operations/cert-rotation.md) |
| GDPR erasure (crypto-shred) | `SubjectKeyRegistry` (`encrypt_for`/`decrypt_for`/`destroy`) | [data-erasure](../operations/data-erasure.md) |

The adopter/auditor control map (what Mycelium provides vs. what you own) is the
[shared-responsibility matrix](../operations/shared-responsibility-matrix.md).

### Three questions an auditor asks

```bash
cargo run --example auditor_questions --features tls,compliance
```

Not the questions an architecture diagram answers — narrow, awkward ones about **evidence**:

| The question | The mechanism | What a bad answer sounds like |
|---|---|---|
| **Who actually did this?** | `GatewayCaller` | *"the gateway node did it"* — true, useless, identical for every client |
| **Can you prove the log was not edited?** | the sealed chain + `AuditSink` | *"we trust our operators"* |
| **Can you erase one person?** | `SubjectKeyRegistry` | *"we deleted the row"* — from a mesh that replicated it |

Three details the example makes checkable rather than asserting:

- **`GatewayCaller` cannot be constructed by an application.** It is `#[non_exhaustive]` with no
  public constructor, so only the gateway's auth layer mints one from a credential it verified. An
  identity the application can fabricate is one an auditor cannot use.
- **An edited chain fails to verify — and *how* it fails is the interesting part.** A corrupted
  record no longer decodes, so it drops out of the stream, and the hole it leaves is a
  `SequenceGap`. You cannot corrupt a record into invisibility, because the chain counts as well as
  links. Tamper-*evident*, not tamper-proof: anyone with disk access can change the bytes; what they
  cannot do is make the chain agree with them afterwards.
- **Erasure is cryptographic, because deletion would be a lie.** You cannot un-gossip bytes: an
  entry that propagated is on every replica's disk, and a delete cannot reach a partitioned node.
  So personal data is envelope-encrypted per subject and erasing the subject **destroys the key**.
  The ciphertext stays exactly where it is and becomes unreadable *everywhere at once*, including on
  the node that was offline when the request came in. That is a stronger property than deletion, and
  it is the only one that is true.

### Identity proofs: on by default, and what turning them off means

**These proofs guard a node's key history, not whom a node trusts now**: only a certificate record gives a key
trust. The history is what
audit verification reads, to check records an older key signed.

`require_identity_proofs` rejects an identity entry this node cannot authenticate. It is **on by
default** (post-360 plan row S; [deprecations §41](deprecations.md)), and it is inert without
`[tls]` — no identity is published or read there, and nothing warns.

Every TLS node publishes a **sealed** record — `sys/identity-signed/{node}` — carrying its key
history **and** the proof that authenticates them in **one** KV entry. That matters because the
older form was *two* entries, `sys/identity/` and `sys/identity-proof/`, which are two gossip
messages with no ordering between them: a peer requiring proofs could learn the identity first,
reject it, and hold **no key** for that node until the proof arrived. One entry cannot arrive in two
parts, so the window is closed **by construction rather than by timing**. With proofs required,
**only the sealed record is accepted**.

**What the default closes.** With proofs off, an admitted member could garble another node's sealed
record and write a bare `sys/identity/{node}` key list naming its own key — a valid frame under its
own signature — and every receiver merged the key into that node's history. It then verified forged
audit records for the node. To opt out anyway:

```toml
require_identity_proofs = false     # or GOSSIP_REQUIRE_IDENTITY_PROOFS=0 (a strict boolean)
```

Check that every node writes the sealed record:

```bash
curl -s localhost:PORT/gateway/kv/keys | grep -c 'sys/identity-signed/'
```

**See it.** `cargo run --example identity_one_record --features tls,compliance` starts two nodes
that both *require* proofs, prints the byte counts that are the argument — **129 = 1 + 32 + 96** as
one entry against 32 + 96 as two — and shows one node verifying the other's signed claim, which it
could only do with the other's certificate record in hand.

**And the limit it does not close.** The *history* of a node you have never seen is taken on first sight, since there is
nothing yet to check it against. Nothing is trusted now because of it, but audit records under such a key verify, whenever they
were written: verify a node's audit chain at a node that has met it.

**A node of another wire version is refused.** A node speaks one version of the mesh's frames (`WIRE_VERSION` in
`mycelium-core/src/framing.rs`) and refuses any other from the first five bytes: nothing it sends is decoded, stored or
passed on, and the refusal is counted and logged. Operator procedure:
[operations/deployment.md § Rolling upgrades](../operations/deployment.md#rolling-upgrades).

**Audit retention.** SkillRunner audit records are ordinary KV entries with no
lifetime of their own (a KV entry has no TTL): they stay until overwritten or
deleted, and are lost with every replica. For regulatory retention (e.g. 7-year
HIPAA requirement), configure a WAL-backed audit sink or hook the audit records
into an external SIEM via a scan loop.

→ Next: [10-language-bridges.md](10-language-bridges.md) — calling Mycelium from Python and TypeScript.
