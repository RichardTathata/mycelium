---
theme: secure
---

# Secure the gateway

```mermaid
flowchart LR
  accTitle: What a request meets at the gateway
  accDescr: A request comes over HTTPS. The gateway asks who it is, by a token or by the sign-on of your organisation. Then it asks whether this caller has the right for this address. A few addresses are open to everybody.
  C["a caller"] -->|"HTTPS"| W{"who are you?<br/>a token, or<br/>your sign-on"}
  W -->|"unknown: 401"| X["refused"]
  W --> S{"may you use<br/>this address?"}
  S -->|"no: 403"| X
  S -->|"yes"| N(("the node"))
  C -->|"/health, /ready,<br/>/stats, /metrics"| N
```

## What it is

The gateway is the door through which everything comes that is not a node itself: your programs in Python and TypeScript, agents, dashboards, people. It
speaks HTTP. This page closes it: with HTTPS, with a token for each caller, and with rights that are as narrow as the work.

## Why it matters

The token of the dashboard stood in a screenshot that somebody in Riverside sent round. It was the one token for everything, as it had been since the first
day. Had the dashboard had one of its own, with the right to look and nothing else, it would have been a nuisance and not a night's work.

## When to use it, and when not

- **Use it** on every node with an `http_port` that anything but this machine can reach.
- **On your own machine** the gateway listens to this machine only, and needs nothing of this.
- **Not** for the traffic between the nodes: that has [certificates of its own](../operations/cert-rotation.md).

## How

### Start with this

<!-- snippet: tests/fixtures/pages/secure/gateway.toml#gateway -->
```toml title="tests/fixtures/pages/secure/gateway.toml"
http_port = 8300
http_addr = "0.0.0.0"                    # others can reach it, so it needs HTTPS and tokens

[tls]
auto_cert_dir = "tls"                    # the node's own certificate, which the next line uses too

[gateway_tls]                            # HTTPS

[[gateway_named_tokens]]
name   = "orders"
token  = "a-long-random-text"            # or the variable GOSSIP_GATEWAY_NAMED_TOKENS
scopes = ["mcp:invoke"]

[[gateway_named_tokens]]
name   = "dashboard"
token  = "another-long-random-text"
scopes = ["fleet:read"]
```

A node whose gateway others can reach does not start without a way to check who calls. Leave it so: `gateway_allow_unauthenticated` takes this protection
away.

### Give each caller a token of its own

Each entry has a name, a secret and a list of rights. The name is what shows up in the records, and the secret never does. So you can see who did something,
and take away one token without touching the others. Make the secrets with `openssl rand -hex 32`.

A caller gets only what it needs:

| The caller | Rights |
|---|---|
| uses MCP tools | `mcp:invoke` |
| calls models through prompt skills | `llm:invoke` |
| reads and writes the shared state | `kv:read`, `kv:write` |
| serves work through the gateway | `mesh:serve` |
| a dashboard | `fleet:read` |
| reads the audit log | `audit:read` |
| changes how the fleet is run | `govern:read`, `govern:write` |

[All rights](../operations/rbac.md#2-scope-vocabulary-gateway-acls) are in the reference. Some things to know:

- `*` is everything. So is the single `gateway_auth_token`. Use neither for a program.
- `mesh:write` is broad: it opens the raw calls to other nodes. Few programs need it.
- There is no `kv:*`. Name each right. A word of that kind stops the start.
- An address that is on no list needs the right `admin`.

These tables need a build with `compliance`, as the ready-made program is. A build without it does not start with them.

### Let people sign on with your organisation

People should not have tokens in a file. If your organisation has a sign-on service that speaks OIDC, such as Entra ID, Okta, Auth0, Keycloak or Google, the
gateway takes its tokens:

<!-- snippet: tests/fixtures/pages/secure/sign-on.toml#oidc -->
```toml title="tests/fixtures/pages/secure/sign-on.toml"
[oidc]
issuer      = "https://login.riverside.example/"   # exactly as in the token
audience    = "mycelium"
group_claim = "groups"

[oidc.group_scopes]
operators = ["fleet:read", "govern:read", "govern:write"]
auditors  = ["audit:read"]
```

- `issuer` and `audience` must be exactly as in the token. `audience` is the id under which you registered this application there.
- `group_claim` is the field of the token that holds the groups. It differs from service to service, and is the first thing to check if a person is known and may
  do nothing ([for each service](../operations/sso.md#3-per-vendor-config-differences-are-just-group_claim--issuer)).
- If you have an [egress list](confinement-and-egress.md#name-the-hosts-that-a-node-may-call), the service must be on it, and so must the host with its keys, which can
  be another one.

If the service does not answer, the node goes on with the keys it has, for a day at most. A node that has never reached it has none, and refuses everybody.

### Use HTTPS

Without it, every token can be read on the way. There are two good ways:

| | Good if |
|---|---|
| `[gateway_tls]` in the node's file, as above | you have no proxy. Without more, the node shows its own certificate. Callers must know the fleet's CA, and call the address and not a name |
| a proxy in front, and the gateway on `127.0.0.1` | you have one already, or need a certificate with a name that browsers know |

For a certificate of your own, set `cert_pem_path`, `key_pem_path` and `bulk_ca_pem_path`. It must hold the node's address as well as its name.

**With a proxy, large payloads go round it.** Nodes fetch them from each other's gateway directly, and without `[gateway_tls]` they do so in the clear. If that matters,
let the gateways speak HTTPS themselves.

### Know what stays open

| Address | What anybody can see there |
|---|---|
| `/health`, `/ready`, `/stats`, `/metrics` | how the node is, and many numbers about it |
| the agent card, `/.well-known/agent-card.json` | the skills that the node offers |
| `/bulk/{id}` | one large payload, for whoever knows its random address |
| the pages of [AgentFacts](../features/agentfacts.md), if your program offers them | what the nodes say of themselves in public |
| `/a2a`, if you turned it on | **calls without a token.** Only [a rule](../guide/20-authorising-actions.md) closes it |

If nobody outside needs the first four, close them in your proxy or firewall. Everything else asks for a token, also addresses that you add in your own program, unless you
declare them public.

### Keep one caller from taking all

At most 1,024 connections are served at once ([`gateway_max_connections`](../reference/configuration.md#gateway_max_connections)). One that says nothing for ten seconds at the
start is closed. There is no limit for each caller. If strangers can reach the door, put something in front of it that has one.

### Let a page in a browser read

A page from another address may read the gateway only if you name it in [`gateway_cors_origins`](../reference/configuration.md#gateway_cors_origins). This opens reading, and only for
a few addresses ([which](../operations/rbac.md#cross-origin-reads-what-a-listed-page-can-see)).

### Try it

```bash
NODE=https://10.0.0.12:8300
ask() { curl -s -o /dev/null -w '%{http_code}\n' --cacert tls/ca-cert.pem "$@" "$NODE/gateway/fleet"; }
ask                                              # 401: no token
ask -H "Authorization: Bearer $ORDERS"           # 403: a token without this right
ask -H "Authorization: Bearer $DASHBOARD"        # 200
```

The first two are the important ones. Do them again after each change.

## Limitations

- **Limitation:** a token says which program calls, and not which person sits behind it. For people use the sign-on
  ([who a provider sees](../features/gateway-caller-identity.md)).
- **Limitation:** a token is good until you take it out of the file and start the node again ([the gateway](../features/http-gateway.md)).
- **Limitation:** a right opens an address, and does not look at what is in the request. Whether these thirty portions are in order is for
  [a rule](../guide/20-authorising-actions.md) to say.
- **Limitation:** whoever holds `mesh:write` can veto an action that waits for approval. Nobody can approve one that way ([roles](../operations/rbac.md)).

## Examples that show this

- [Two doors](../examples/two-doors.md): a call without a token at both doors, and one rule behind them.
- [Two domains](../../templates/two-domains/README.md): gateways with HTTPS and named tokens, in two organisations.

## Reference

- [The gateway](../features/http-gateway.md), [HTTPS](../features/gateway-tls.md), [sign-on](../features/gateway-sso.md),
  [who a provider sees](../features/gateway-caller-identity.md).
- [All rights, and every refusal](../operations/rbac.md), [HTTPS in detail](../operations/gateway-tls.md), [sign-on in detail](../operations/sso.md).
