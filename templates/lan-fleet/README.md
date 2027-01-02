# lan-fleet

A fleet of the published `mycelium` node on your own machines, each connection mutual TLS under a CA you hold. There is
no program to build: a list of nodes, one configuration, and a script that makes the certificates.

```bash
export MYCELIUM=$(command -v mycelium)
bash fleet.sh setup                     # ca/, and fleet/one, fleet/two, fleet/three
for n in one two three; do bash fleet.sh start $n; done
bash fleet.sh peers one                 # 2
for n in one two three; do bash fleet.sh stop $n; done
```

That is three nodes on one machine, to see it work. For your own, before `setup`, put each machine's address in
`nodes.conf`, the one the others reach it at. After it, copy each `fleet/<name>/` to its machine and run
`mycelium -c node.toml` in it. Gossip is TCP on the port `nodes.conf` names, and UDP on the same port where the failure detector
SWIM is on (`swim_failure_detector`). Open between the machines, and to nobody else, what you use.

To run a node in the published image instead, mount its directory at `/var/lib/mycelium`, set `GOSSIP_ADVERTISE_ADDRESS` to the
machine's address, and first give the directory to the image's user, since `setup` makes it readable for you alone:
`sudo chown -R 65532:65532 fleet/<name>`.

| File | What it holds |
|---|---|
| `nodes.conf` | the nodes: a name, an address and a port each |
| `node.toml` | the configuration every node gets, filled in by `setup` |
| `fleet.sh` | the steps above |
| `ca/` | the CA. Whoever holds `ca/ca-key.pem` can make a member: keep it on the machine where you run `setup`, and back it up |
| `fleet/<name>/` | one node's all: its configuration with its gateway's token, its certificate and key, the CA's certificate |

**Change a node's file here, and copy it.** What is changed on the machine alone is lost with the next copy.

**Another node.** Add its line to `nodes.conf` and run `setup` again. The new one gets a directory and finds the others, and has the authorities' keys
(`membership_authorities`, `capability_authorities`) that the others have here. If one of those has none, `setup` says which, and if they differ it adds
nothing until they are the same. Every other node keeps its
own, with one line of its `node.toml` written again: `gateways`, the nodes whose word it takes for the name of a client. Copy that file to each
machine and start the node again; until then it refuses what a program on the new machine asks of it. A list that you have shortened stays as it is.
**A node that is lost or stolen:** [revoke its key](https://github.com/RichardTathata/mycelium/blob/{{MYCELIUM_TAG}}/docs/operations/cert-rotation.md).

**Without the certificates it does not start.** A node whose address is not loopback refuses to run without `[tls]`; take
the table out of a `node.toml` with your machine's address in it and `bash fleet.sh doctor <name>` says so.

**What this does not establish.** Every member may read and write what any member does: who may call what is the next step,
which the `governed-call` template shows. The gateway answers only on the node's own machine.
