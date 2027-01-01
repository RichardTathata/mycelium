---
theme: operate
---

# Get a node and start it

```mermaid
flowchart LR
  accTitle: From nothing to a running node
  accDescr: Get the program, write a configuration file, let doctor read it, and start the node. The node connects to two nodes it knows and learns the others from them. It reports that it is ready.
  GET["get the program"] --> CONF["write node.toml"]
  CONF --> DOC{{"mycelium doctor"}}
  DOC -->|"would start"| RUN(("node"))
  DOC -->|"would refuse, and why"| CONF
  RUN --> PEERS(("two known nodes"))
  RUN --> READY["/ready answers 200"]
```

## What it is

A node is one process. It is either your own program with the library in it, or the ready-made program `mycelium`. Each
release offers that program for Linux (x86-64 and ARM) and macOS (ARM), and as a container image.

## Why it matters

The food bank in Riverside wants a node on a small machine in the store room, and nobody there writes Rust. One download,
one file and one command are enough. If the file is wrong, they want to read that before the machine is on the shelf, not
on Saturday.

## When to use it, and when not

| Your program is | Use |
|---|---|
| in Rust | the library in your program: [installation](../guide/installation.md) |
| in Python or TypeScript | the ready-made program, and the SDK that talks to it |
| nothing; the node shall run components from a library | `mycelium-stem`, which comes with it: [a fleet that grows](../develop/a-fleet-that-grows.md) |

## How

### Get the program

[The published node](../guide/installation.md#the-published-node) has the download commands, and says how to check where a
file was built. The Linux programs need glibc 2.36 or newer and `libssl3`.

### Write its configuration

<!-- snippet: tests/fixtures/pages/node.toml#node -->
```toml title="tests/fixtures/pages/node.toml"
bind_address    = "10.0.0.12"          # where this node listens for other nodes
bind_port       = 7946
bootstrap_peers = ["10.0.0.10:7946", "10.0.0.11:7946"]   # two nodes that are usually up
cluster_name    = "riverside"          # a label for your dashboards, nothing more

http_port          = 8300              # the gateway: health, numbers, the SDKs
http_addr          = "127.0.0.1"
gateway_auth_token = "change-me"       # or GOSSIP_GATEWAY_AUTH_TOKEN, which keeps it out of the file

[persistence]
base_path = "/var/lib/mycelium"
```

| Port | What it is for | If you leave it out |
|---|---|---|
| `bind_port` | other nodes, over TCP **and** UDP | 8080 |
| `http_port` | the gateway: health, numbers, the SDKs. It must differ from `bind_port` | no gateway |

The name of a node is the address the others use to reach it. Give it one that stays the same after a restart. Do not put a
load balancer before `bind_port`: nodes must reach each other, not just any node.

Most settings can also be an environment variable, such as `GOSSIP_BIND_PORT`. The environment wins over the file.
[The reference](../reference/configuration.md) has all settings, and says which have no variable.

### Ask before you start

`mycelium doctor node.toml` reads the file and the environment as a node does, and starts nothing. It says whether the node
would start, which settings came from where, and which keys it does not know, such as a misspelt one.

### Start it

With the program: `mycelium -c node.toml`. With the image, on a Linux machine with the address 10.0.0.12:

```sh
docker run --network host -e GOSSIP_BIND_ADDRESS=10.0.0.12 -v mycelium-data:/var/lib/mycelium \
  -v "$PWD/node.toml:/etc/mycelium/node.toml:ro" \
  ghcr.io/richardtathata/mycelium:<version> -c /etc/mycelium/node.toml
```

**Always set `GOSSIP_BIND_ADDRESS` with the image.** The program takes its name from the address it listens on. The image
sets that to `0.0.0.0`, whatever your file says, and a node with that name cannot be reached by it. Set the address that the
other nodes use. It must be one that the container itself has: the machine's own with `--network host`, or the container's on
a network that all nodes share. An address that exists only outside, behind published ports, does not work.

The image runs as a user without rights, whose directory is `/var/lib/mycelium`. Point `base_path` there, and keep that
directory on a volume.

In your own program, set the same fields, then make the node and start it. This is one of three nodes of an example:

<!-- snippet: examples/observed_fleet.rs#configure -->
```rust title="examples/observed_fleet.rs"
let mut cfg = GossipConfig::default();
cfg.bind_port = first_gossip + i;
cfg.http_port = Some(first_http + i);
cfg.cluster_name = Some("observed".into());
cfg.gateway_auth_token = token.clone();
cfg.gateway_cors_origins = origins.clone();
cfg.bootstrap_peers = (0..NODES)
    .filter(|j| *j != i)
    .map(|j| NodeId::new("127.0.0.1", first_gossip + j))
    .collect::<Result<_, _>>()?;
let agent = Arc::new(GossipAgent::new(NodeId::new("127.0.0.1", first_gossip + i)?, cfg));
```

Give `bind_port` and the port in the node's name the same value. The environment variables count only if your program calls
`apply_env_overrides()` or `load_from_file()`.

### Open the gateway to others

The gateway listens on the machine itself (`127.0.0.1`) unless you set `http_addr`. On any other address it does not start
without a way to check who calls, such as `gateway_auth_token`. Put [HTTPS](../operations/gateway-tls.md) on it too, since a
token that travels in the clear is not a secret. In a container without `--network host`, the gateway must listen on an address of the container, and you
publish its port with `-p 8300:8300`.

### Let only your own nodes in

Without `[tls]`, every program that reaches `bind_port` and speaks the same version is in. Give each node a certificate of
your own authority before you leave your desk: [certificates](../operations/cert-rotation.md).

### See that it is there

`/ready` on the gateway answers 200 when the node has started; use it for a readiness probe. `/health` answers 200 while the
process lives. `/stats` shows `peers`: 0 means that the node is alone.

### Stop it

Send SIGTERM or SIGINT, as `docker stop`, Kubernetes and systemd do. The node takes back its offers, so that nobody calls it
any more, ends its work and writes its last state. Allow it ten seconds, and some more with persistence on: in Docker with
`-t`, in Kubernetes with `terminationGracePeriodSeconds`.

A second signal ends it at once, as if it had been killed. What was not yet on disk is lost.

In your own program, create `mycelium::shutdown::ShutdownSignal` before the node starts, wait for it, and then call
`agent.shutdown()`.

### On Kubernetes and in the cloud

Use a StatefulSet, with a headless Service for stable names and one volume for each pod. Never share a volume between pods: a
second node on the same data is refused. [The manifests](../../deploy/kubernetes/README.md) and
[the Terraform files](../../deploy/terraform/README.md) in the repository show the shape for a demonstration. They have no
volumes, no certificates and an open gateway, so add those before you depend on it.

## Limitations

- **Limitation:** there is no Helm chart, and no ready-made file for a production cluster
  ([what the manifests leave out](../../deploy/kubernetes/README.md)).
- **Limitation:** there is no program for Windows, nor for a Linux with an older glibc. Build it yourself
  ([the published node](../features/published-node.md#when-to-use-it-and-when-not)).
- **Limitation:** `mycelium doctor` cannot see what your own program adds in code, and it does not read the data on disk
  ([doctor](../features/doctor.md#when-to-use-it-and-when-not)).

## Examples that show this

- [`observed_fleet`](../../examples/README.md#the-capability-matrix): three nodes with a gateway each, started and stopped in
  order. Run `cargo run --example observed_fleet --features metrics`.
- [The first hour](../develop/first-hour.md): download the program, start it from a small project and make a call, without
  a toolchain.

## Reference

- [Configuration](../reference/configuration.md): every setting, its default, and what happens with a bad value.
- [Doctor](../features/doctor.md) and [the published node](../features/published-node.md).
- [Keep state on disk](../operations/deployment.md#persistence-modes), and
  [the readiness checklist](../operations/production-readiness.md) before you go live.
