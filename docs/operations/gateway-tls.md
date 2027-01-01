# Gateway TLS

↑ [operations](README.md)

The embedded HTTP gateway (`http_port`) serves the REST/SSE/WS surface — capability advertise,
KV, signals, RPC, governance, audit query. **By default it is plaintext HTTP.** Bearer tokens and
OIDC JWTs sent to `/gateway/*` therefore traverse the wire in the clear unless you terminate TLS.
Two supported ways to fix that (SOC 2 CC6 "encryption in transit"):

## Option 1 — front it with a TLS-terminating proxy (unchanged, always available)

Run the gateway on loopback (`http_addr = "127.0.0.1"`, the default) behind nginx / Envoy / a
service-mesh sidecar that terminates TLS with your own cert. Nothing to configure in Mycelium.
This is the right choice when you already run a proxy/mesh or want a hostname cert managed centrally.

## Option 2 — native gateway TLS (`GossipConfig::gateway_tls`, 2026-07-22)

Set `gateway_tls` and the gateway serves HTTPS directly — no proxy required. It is **server-side
TLS only** (no client-cert demand), unlike the mutually-authenticated gossip transport (`tls`), so
ordinary HTTPS clients (curl, browsers) connect normally. **The SDKs through `mycelium-py` 0.2.8,
`mycelium-ts` 0.2.2 and `langgraph-checkpoint-mycelium` 0.3.1 do not:** each builds an `http://` URL
(`mycelium-py/src/mycelium/agent.py`, `mycelium-ts/src/agent.ts`, the checkpointer's `saver.py`), so from them
a gateway serving only HTTPS is reached only through something on the client's side that originates TLS (a
service-mesh sidecar, a local proxy). Check your SDK's README for a `scheme` option before relying on it.

**What the gateway itself bounds** (since the release after 2.39.0, external review 2026-10-31 R5; both options'
listener): a connection must finish its TLS handshake, then send its first request's preface, each within
`handshake_timeout_ms` (default 10 s), or it is closed; at most `gateway_max_connections` (default 1024) are served
at once, and a further client waits in the listen backlog. A connection that keeps talking holds its slot, so an
exposed gateway still wants a per-source or rate limit in front of it — a proxy's, a load balancer's, or a firewall's
([configuration § the fields](../reference/configuration.md), [deprecations §78](../guide/deprecations.md)).

```rust
use mycelium::{GossipConfig, GatewayTlsConfig, TlsConfig};

let mut cfg = GossipConfig::default();
cfg.http_port = Some(9443);

// (a) Reuse the node identity cert — all three fields None. Requires `tls`.
cfg.tls = Some(TlsConfig::default());
cfg.gateway_tls = Some(GatewayTlsConfig::default());

// (b) Operator-supplied cert with a real hostname SAN (browser trust):
// `GatewayTlsConfig` is `#[non_exhaustive]`: start from `default()` and assign (deprecations §109).
let mut gw = GatewayTlsConfig::default();
gw.cert_pem_path = Some("/etc/mycelium/gateway-cert.pem".into());
gw.key_pem_path  = Some("/etc/mycelium/gateway-key.pem".into());
// Required with an operator cert (R7): the CA that signs the fleet's gateway certificates,
// which a bulk fetch from a peer's gateway is verified against.
gw.bulk_ca_pem_path = Some("/etc/mycelium/gateway-ca.pem".into());
cfg.gateway_tls = Some(gw);
```

**Which cert?**

| Mode | Cert used | Trust story |
|---|---|---|
| `cert_pem_path` and `key_pem_path` `None` (default; `bulk_ca_pem_path` optional, operator roots a bulk fetch trusts beside the fleet CA) | The node identity cert (from `tls`), served with no client-cert demand | Carries an **IP SAN** only — fits **CA-pinning clients** and proxied setups, **not** hostname/browser trust. Requires `GossipConfig::tls` (else startup errors). Rotates automatically with the node identity (hot cert rotation). |
| `cert_pem_path` + `key_pem_path` | Your PEM cert chain + PKCS8 key | Use a cert with a real **DNS SAN** for browser/hostname clients. Both fields must be set together. You own its rotation. |

**Feature gate.** Native gateway TLS needs the `tls` feature (which `compliance` implies). A
`[gateway_tls]` table in a build without `tls` **refuses to start** by name (since 2.18.1) — it is never
silently plaintext.

**Start-time binding (since 2.20.0).** `start()` binds the gateway port and loads its certificate before
the node reports ready. A port already in use, or an unreadable `cert_pem_path` / `key_pem_path`, fails
`start()` with `InvalidField { field: "gateway", .. }` naming the address and the cause, rather than
leaving a dead listener behind a node that answers `/ready`. Free the port or fix the paths and start
again.

**Bulk transfers are covered under native gateway TLS (since R7 of the external review of 2026-10-31).** A
`bulk_call` stages its payload on the caller's gateway and the responder fetches it from there. A caller whose
gateway serves TLS says so on its ticket, and the responder fetches over `https`, verifying the caller's gateway
certificate **by the caller's IP address** — the address its frames came from — against the union of two root sets:

- the fleet CA from `[tls]`, with the mesh's removal and revocation checks (a node-cert gateway's certificate);
- `bulk_ca_pem_path`, when set: the CA that signs the fleet's operator certificates. A fleet certificate the fleet
  check refuses (removed, revoked, expired) is never re-tried against these.

So a fleet may mix node-cert and operator-cert gateways, provided every node that fetches from an operator-cert
gateway names its CA in `bulk_ca_pem_path`. On a node serving a gateway (`http_port` set) on an operator certificate,
`start()` refuses by name (`InvalidField { field: "gateway_tls.bulk_ca_pem_path" }`) unless `bulk_ca_pem_path` is set
**and the node's own certificate verifies against it for the node's own IP address**: each operator certificate must
carry its node's **IP SAN** as well as any hostname. A `bulk_ca_pem_path` that cannot be read or holds no certificate
is refused the same way. The operator certificate is read once at `start()`; to rotate it, replace the files and
restart. The node-cert gateway presents the current identity at every handshake, so after `rotate_identity` it serves
the new certificate at once.

**A gateway without TLS serves the payload in the clear.** The ticket is still the caller's, shown by its signature under `[tls]`, but whoever can change traffic between the two
hosts can read and change the payload.

A fetch whose certificate does not verify fetches nothing, and a fetch is never retried in plaintext; nor is a status
other than 2xx, or a payload over `max_bulk_payload_bytes` (default 64 MiB), handed to the handler. Each such refusal
is logged with its reason and counted (`SystemStats::bulk_fetches_refused`, `mycelium_bulk_fetches_refused_total{reason}`)
— the caller sees only its `Timeout`. The `https` fetch client keeps no idle connections and resumes no TLS session, so
every fetch is a full handshake checked against the live removal and revocation sets (the reason the mesh turned
resumption off). **The cost** is one TCP connection and one full TLS handshake per fetch; bulk is for payloads large
enough that this is small beside the transfer. Both bulk fetch clients **ignore `HTTP_PROXY`, `HTTPS_PROXY` and
`ALL_PROXY`**: a fetch goes straight to the address the caller's mesh frames came from, and a proxy would put a third
party between two members.

**A gateway certificate from the fleet CA must be a mesh certificate.** A responder judges a certificate the fleet CA
issued by the mesh's own check, which accepts only a mesh certificate (an Ed25519 identity key, names it can read) and
whose refusal is final. So an operator certificate (`cert_pem_path`) issued by the fleet CA — an ECDSA leaf from
`ca-key.pem`, say — refuses `start()` by name; serve the node certificate (leave `cert_pem_path` and `key_pem_path`
unset), or issue the gateway certificate from a separate operator CA and name that CA in `bulk_ca_pem_path`.

**The address is taken as given.** The start check verifies the certificate for the IP the node advertises in its node
id, exactly as written (an IPv6 address is bracketed in the fetch URL). A node advertising an unspecified address
(`0.0.0.0` or `::`) cannot be fetched from, and is not refused for it — **not built**.

**Where the trust lives.** `bulk_ca_pem_path` is a field of `gateway_tls`, so only a node with `gateway_tls` can name
operator roots. A responder whose own gateway is plaintext trusts the fleet CA alone and cannot fetch from an
operator-cert gateway; giving it `gateway_tls` to name the CA also makes its own tickets `https`. A trust setting
separate from the node's own gateway is **not built**.

**Not covered:**
- **A plaintext gateway still carries bulk payloads in the clear.** Without `gateway_tls` the caller's ticket says
  `http`, and the payload crosses the network unencrypted whatever `[tls]` does for the mesh.
- **A TLS-terminating proxy in front of a plaintext gateway is bypassed for bulk.** The ticket names the gateway's own
  `http_port` and the scheme `http`, and the responder fetches from the caller's IP directly, not through the proxy.
  Under a proxy, bulk payloads are plaintext between nodes; use native gateway TLS where bulk matters.
- An integrity check on the payload beyond TLS (no per-payload signature); the fetch target is still the address the
  caller's frames came from.
- A responder older than R7 drops an `https` ticket, so a call to it times out until it is upgraded — as every bulk call
  to or from a TLS gateway did before R7.

**Behaviour.** The listener terminates rustls per connection on Mycelium's explicit provider
(`mycelium_core::tls::crypto_provider()`: aws-lc-rs, the hybrid key exchange `X25519MLKEM768` offered first, X25519,
P-256 and P-384 after it; [post-quantum plan PQ1](../plans/post-quantum.md#pq1)) and serves the axum app over the TLS
stream. A client that offers the hybrid group negotiates it; any other connects on a classical group. The certificate
and its signature stay classical. On shutdown it stops accepting; in-flight connections drain. A handshake from a
client that does not trust the cert simply fails — the gateway never falls back to plaintext.

## Verifying

```bash
# node-cert mode — pin the generated cluster CA (IP SAN matches 127.0.0.1):
curl --cacert ./mycelium-tls/ca-cert.pem https://127.0.0.1:9443/health
# operator-cert mode with a hostname SAN:
curl https://gateway.example.com:9443/health
```

Regression gate: `agent::http::tests::test_gateway_serves_native_tls` (a rustls client validating
against the generated CA completes a real handshake and gets `/health` 200; a plaintext client fails).

## Shared-responsibility note

**A gateway on loopback behind a proxy is as open as the proxy makes it, and the node does not see that.** It reads `http_addr`, so it starts on loopback with no credential, and with `/a2a` and no action evaluator, which it
refuses elsewhere. Configure both before you put a proxy in front.

Encryption-in-transit for the gateway is **Shared**: Mycelium provides native TLS *or* you terminate
with a proxy — pick one; do not leave the gateway plaintext on a routable interface. See the
[shared-responsibility matrix](shared-responsibility-matrix.md).
