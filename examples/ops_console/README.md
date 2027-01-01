# The Ops Console

One page that shows several nodes side by side. It runs in your browser and asks each node itself. There is no server behind it, and nothing keeps what it has seen. It can only read.

It is an example, to copy and to change. For numbers over time, let Prometheus read `/metrics` ([watching the fleet](../../docs/operate/watching-the-fleet.md)).

## How to run

Three nodes to look at, and a place to serve the page from:

```bash
cargo run --example observed_fleet --features metrics
python3 -m http.server 8099 --bind 127.0.0.1 --directory examples/ops_console
```

Then open `http://127.0.0.1:8099/?nodes=127.0.0.1:9061,127.0.0.1:9062,127.0.0.1:9063`.

For nodes of your own, name the address of the page in the configuration of **each** node. Otherwise a browser does not show the page their answers:

```toml
gateway_cors_origins = ["http://127.0.0.1:8099"]
```

| In the address of the page | |
|---|---|
| `?nodes=a:9061,b:9061` | the nodes. With HTTPS write `https://…` |
| `&tab=Guarantees` | begin with this tab |
| `&once` | read once, and not every two and a half seconds |

If the nodes ask for a token, type it into the page. Do not put it into the address, since the browser remembers that. The page sends it only to nodes that you have added or confirmed.

## What it reads

| Tab | Route(s) | Shows |
|---|---|---|
| Overview | `/stats` | node runtime and tripwire counters; across the nodes, one row each |
| Fleet | `/gateway/fleet` | each node's view of the fleet (members, load, opacity, convergence) |
| Diagnose | `/gateway/diagnose` | what each node finds wrong, in words |
| Guarantees | `/gateway/guarantees` | each guarantee's resolution on each node, and the profile each selected |
| Governors | `/gateway/govern` | the governor snapshot: control profile, tuning parameters, electorates seen |
| Tuples | `/gateway/tuple/overview` | the tuple-space companion's stages, from each node's gossip view |
| Integrity | `/stats` · `/gateway/kv/keys?prefix=grp%2F` · `/gateway/kv/keys?prefix=sys%2Fidentity` · `/gateway/fleet` | the preconditions of the refusals (below) |
| Audit | `/gateway/audit` | the tamper-evident **signed audit trail** (nodes built `--features compliance`) |
| KV | `/gateway/kv/keys` | the key set by prefix, per node — a column that differs is a view that has not converged. The route leaves out the names under `grant/`, `mailbox/`, `audit/`, `sys/audit/`, `sys/audit-checkpoint/`, `sys/client-cert/`, `mandate/`, `rights/`, `sched/` and `call/`, so those namespaces do not appear in the map; nor do a component's log streams (`log/cn/`, `log/wiki/`, `log/reason/` and the same three under `clog/`), so the `log/` and `clog/` counts are application streams only |
| Metrics | `/metrics` | Prometheus series (nodes built `--features metrics`) |

Other pages can offer a link to themselves here: a node writes the address under `ui/viz` and a name under `ui/label`.

Each node has one state: `ok`; `blocked`, it cannot be reached or does not name this page; `unauthorized`, the token is missing or has not the right; `absent`, this node has no such thing; or `error`.

## The Integrity tab

Much of what protects a fleet is that a node refuses something, and a refusal that was not needed cannot be seen. So this tab shows whether the conditions are there: is there a fixed list of voters, does every node have a proven identity,
does one node do too much, and has anything been counted that should be 0? It does not say "no attack took place". One page cannot know that.

The page is [`index.html`](index.html), and the three nodes are [`observed_fleet.rs`](../observed_fleet.rs). CI opens every tab against them.
