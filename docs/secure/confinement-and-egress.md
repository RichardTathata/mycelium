---
theme: secure
---

# Limit what work can reach

```mermaid
flowchart LR
  accTitle: Three walls around work that you did not write
  accDescr: A component runs without files and network. A command that a host starts reads and writes only what its file names. An agent of somebody else runs in a place of its own, from which only the gateway can be reached. What the node itself calls is on a list.
  A["an agent<br/>of somebody else"] -->|"the only way out"| G{{"gateway"}}
  G --> N(("node"))
  N --> C["a component:<br/>no files, no network"]
  N --> K["a command:<br/>only what its file names"]
  N -->|"only hosts on the list"| O["outside"]
```

## What it is

Who may do something is one question. What can go wrong if somebody you let in turns out bad is another one. Here you draw walls around
work, so that the answer is "not much". There are four of them, and each holds something else back.

| Wall | Around | Who builds it |
|---|---|---|
| the sandbox | a component that a stem installs | always there |
| the confined command | a program that a stem starts after an install | you, with a table in the unit file |
| the egress list | the calls that the node makes itself | you, with a table in the node's file |
| the confined fleet | agents whose code you do not know | you, with the network of your platform |

## Why it matters

A model that Riverside tried out was told, in a text that it read, to send the address list to a stranger. It tried. On the machine where it
ran, only the gateway could be reached, and the gateway had no such tool. In the logs it is one refused connection. Without the wall, nobody
would have noticed it.

## When to use it, and when not

- **Use the egress list** on every node that calls out.
- **Use a confined fleet** as soon as agents run whose code is not yours.
- **Not instead of** saying who may do what. Work inside the walls still does whatever the tools allow
  ([authorising actions](../guide/20-authorising-actions.md)).

## How

### Name the hosts that a node may call

<!-- snippet: tests/fixtures/pages/secure/egress.toml#list -->
```toml title="tests/fixtures/pages/secure/egress.toml"
[egress]
allow_hosts = ["api.weather.example", ".riverside.example"]   # one host, and one name with all that end in it
```

An empty list allows everything. As soon as one name is in it, all others are refused, also when a permitted host sends the node on to another
one. The list holds for calls that the library makes: to MCP servers, models, probes, partners, the sign-on service and libraries of components.

**It does not hold for calls that your own program makes,** and it goes by names, not addresses. Use the firewall of your platform as well.

### Keep a key out of the hands that use it

A tool needs a key for an outside service. Do not give it the key. Give the node the key, and the tool a placeholder:

<!-- snippet: tests/fixtures/pages/secure/egress.toml#credential -->
```toml title="tests/fixtures/pages/secure/egress.toml"
[[egress_credentials]]
name        = "weather"
host        = "api.weather.example"      # exactly this one
path_prefix = "/v1"
form        = "header"                   # or "bearer"
header      = "x-api-key"
value_file  = "/run/secrets/weather"     # read once, when the node starts
```

The tool sends `mycelium-credential:weather` where the key would stand. The node puts the key in when the request goes to this host, and
refuses it anywhere else. The key appears in no log and no record. If the host sends the request on to another one, the key stays behind.

This works for served models, declared MCP servers, confined commands, and your own code through `agent.egress_credentials()`. It does not work for
a key in the address or in the body of a request.

### What a component cannot do

A component has no files, no network, no environment variables. It can keep values in a corner of its own, and send signals under its own name.
Its memory is limited, and each call has a time limit. [Installing code safely](installing-code-safely.md#limit-what-it-may-use) has the settings.

### Confine a command that a stem starts

Some things need more than a component, for example loading a model into a local server. The unit file then names a command, and the stem runs it
after the install. **Without more, that command may do what the stem may.** Add a table `[activation.confine]`:

- an empty one is the strictest: it reads the place where the files were put and the programs and libraries of the system, and has no network;
- `read`, `write` and `connect` name what it gets besides;
- `[activation.confine.egress]` names outside hosts. The stem runs a small proxy for them, which also puts in keys.

If the machine cannot do this, the command does not run. It never runs without its walls. It works on Linux and macOS.
[Every key](../reference/unit-file.md#activationconfine) is in the reference.

On Linux, such a command with outside hosts does not pass the production profiles, since the port of the proxy is then open to other addresses too. A
node under such a profile does not start with it.

### Run agents that you do not trust

1. Put them on machines or in pods of their own, apart from the gateway.
2. Let your network permit them one destination: the gateway. The manifests in
   [`deploy/confined-fleet`](../../deploy/confined-fleet/README.md) do this for Kubernetes.
3. **Try it, in both directions.** From an agent's pod, a call to the outside must fail. From another pod, the same call must work. If both fail, you
   have shown nothing. Some networks for Kubernetes accept such rules and do not apply them.
4. Give the agents no certificate of the fleet and no role at your cloud provider. A token for the gateway is enough, with
   [as few rights as possible](securing-the-gateway.md#give-each-caller-a-token-of-its-own).
5. At the gateway and at each node that does the work, let a rule decide every call, and keep [the record](../audit/decisions-and-evidence.md).

`agent.confinement_report()` says which of the node's own settings for this are missing. That the network holds it can never say. That is what step 3 is
for.

### Encrypt what lies on the disk

The walls do not help if somebody carries the disk away. The state that a node keeps can be encrypted: your program brings a cipher, with a key from your
key service, and hands it over with `with_data_at_rest_cipher` before the start.

- Use a cipher that notices changes, such as AES-GCM.
- The same key must be there at each start. Without it the node cannot read its state, and [does not
  start](../operate/persistence-and-recovery.md#when-a-node-does-not-start).
- Look afterwards whether it works: search **both** `wal.bin` and `snapshot.bin` for a value that you know you have written. You must not find it
  in either. An empty file shows nothing: a snapshot is made every few minutes, and when the node stops.
- How many entries there are, and how long each is, can still be seen.
- There is no change of key while the node runs.

It covers the state. The private key of the node and the journals are files of their own, and only the rights of the file protect them.

## Limitations

- **Limitation:** the list goes by names. A permitted name that leads to another address is not noticed
  ([the egress list](../features/egress-allow-list.md)).
- **Limitation:** a confined command is not limited in processor time or memory. Set a limit for the whole process with your platform
  ([confined activations](../features/confined-activations.md)).
- **Limitation:** the gateway records what reaches it. What the network holds back, only the logs of the network show
  ([confined fleet](../features/confined-fleet.md)).
- **Limitation:** the sandbox is as good as wasmtime. Its security fixes come with releases of this library
  ([hosted components](../features/hosted-components.md)).

## Examples that show this

- [Who repairs what](../examples/repair-manuals.md): a host that takes only what its own file lets in.
- `make test-confined-fleet` builds a small cluster, and shows that agents reach the gateway and nothing else.

## Reference

- [The egress list](../features/egress-allow-list.md), [keys at the way out](../features/credentials-at-egress.md),
  [confined commands](../features/confined-activations.md), [their proxy](../features/activation-egress-proxy.md),
  [the confined fleet](../features/confined-fleet.md), [encryption on disk](../features/data-at-rest-encryption.md).
- [The runbook of the confined fleet](../operations/confined-fleet.md), with every setting of its gateway, and
  [what goes out where](../operations/crown-jewel.md#coverage).
- [What an attacker could do](../threat-model.md).
