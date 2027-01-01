---
theme: secure
---

# Install only code that you trust

```mermaid
flowchart LR
  accTitle: Four questions before a component runs
  accDescr: A host asks of each component who signed it, whether that signer may provide this name, whether somebody has accepted it if it is only proposed, and how much it may use. Each no ends the way.
  L["a line in<br/>the catalogue"] --> A{"signed by a key<br/>on my list?"}
  A --> B{"may this key<br/>provide this name?"}
  B --> C{"only proposed?<br/>then accepted?"}
  C --> D{"within<br/>my limits?"}
  D --> R["it runs"]
```

## What it is

Stems install components by themselves, without asking a person. So the decision has to be made before, and be written down where the stem looks: in its
own unit file. This page is about that decision: whose signature counts, for which names, and what the code may use when it runs.

## Why it matters

Any member of the fleet can offer a component. Somebody offers a new `bikes/repair`, it is smaller than the old one, and the hosts would rather have the
smaller. Whether that was the workshop or a bored guest must not depend on who was first.

## When to use it, and when not

- **Use it** on every host that installs. Without a list of trusted keys, a stem does not start, unless its file says `accept_unsigned = true`.
- **If an agent writes components,** all four questions matter, and the third most.
- **Not** for the steps of publishing and renewing: [the life of a component](../operate/capability-lifecycle.md).

## How

### Say whom you trust, and for what

<!-- snippet: tests/fixtures/pages/secure/hosts.toml#hosts -->
```toml title="tests/fixtures/pages/secure/hosts.toml"
[hosts]
kinds                = ["wasm-component"]
trusted_publishers   = ["pair:1111111111111111111111111111111111111111111111111111111111111111"]   # the workshop
trusted_reviewers    = ["pair:2222222222222222222222222222222222222222222222222222222222222222"]   # who accepts a proposal
publisher_namespaces = { "pair:1111111111111111111111111111111111111111111111111111111111111111" = ["bikes", "tool/route"] }
fuel_per_call        = 50000000          # how many steps one call may take
call_deadline_ms     = 2000
memory_limit_bytes   = 67108864          # for each running component
```

Two things belong together here:

- `trusted_publishers`: the keys whose signature counts. A publisher makes one with `mycelium-artifact keygen --out publisher.key`, and sends you the line
  that it prints. The file stays with the publisher.
- `publisher_namespaces`: the names that each key may provide. **A key without an entry here provides nothing.** Without this second limit, the one who may
  bring a route planner could also replace your door lock.

If two keys may provide the same name, the one further up in `trusted_publishers` wins.

Each host decides by its own file. If you take a key out, do it on every host, and start the stems again: a list does not change while a stem runs. What the key
had installed before keeps running only until then.

### Let a person look first

Code that an agent has written should not go to work because the agent says so. Publish it with `proposed = true`. Hosts then load it beside the real one,
under a name with `.shadow` at the end. It gets no work, and can be compared.

Somebody from `trusted_reviewers` then signs it too, with a key made once for this fleet:

```bash
mycelium-artifact keygen --out reviewer.key --fleet-ca ca-cert.pem
mycelium-artifact accept library bikes/repair --key reviewer.key
```

**An acceptance cannot be taken back.** It is good until the line in the catalogue ends, and in the fleets that it names. So accept for your own fleet, and
publish proposals for a short time, with `--expires-in-days`.

### Limit what it may use

| Setting | Limits | Without it |
|---|---|---|
| `fuel_per_call` | the steps of one call, for keys that are not in `operator_publishers` | no limit, and the production profiles refuse the start |
| `call_deadline_ms` | the time of one call | 5 seconds |
| `memory_limit_bytes` | the memory of each running component | 256 MiB |

A call that passes a limit is stopped, and the caller gets an error. The next call starts fresh. A component has no files and no network in any case
([what it cannot do](confinement-and-egress.md#what-a-component-cannot-do)).

Your own components can have more room: put your key into `operator_publishers` as well.

### Check before, and ask after

```bash
mycelium-artifact verify library --unit units/stem.toml
```

This asks the same questions as a host with this file, and names each line that it would refuse. Run it where you build.

If something was not installed, the host knows why. Start it with `--trace-dir`, stop it, and read the trace with `mycelium explain`
([an example](../examples/why-not-installed.md)).

### When a key was stolen

1. Take the key out of `trusted_publishers` on **every** host, and start the stems again. There is no central switch.
2. Publish what you still need with a new key.
3. A line that the thief has signed stays in the catalogue until it expires, and no host of yours takes it any more.

If it was the key of somebody who accepts proposals, do the same with `trusted_reviewers`.

### Code that is installed is not code that is right

A signature says who published it. It says nothing about what the code does. Two more things help:

- [The first example](../examples/first-fleet.md) lets you read the source, and compare the sum, before you sign.
- Programs that are published with this project carry a proof of where they were built
  ([installing](../guide/installation.md)).

## Limitations

- **Limitation:** there is no list of withdrawn components. Somebody who kept a line can offer it again until it expires. Lines end after a year at the latest,
  unless you publish them for longer ([the signed catalogue](../features/signed-catalogue.md#what-it-guarantees-and-what-it-does-not)).
- **Limitation:** each host goes by its own clock when it asks whether a line has expired ([artifacts](../operations/artifacts.md#keys-fleets-and-expiry)).
- **Limitation:** what was installed goes on running when its line expires. After a restart it does not come back
  ([the signed catalogue](../features/signed-catalogue.md)).
- **Limitation:** the processor time of the whole process is not limited from inside. Set that with your platform
  ([hosted components](../features/hosted-components.md)).

## Examples that show this

- [A fleet that grows](../examples/first-fleet.md): an unsigned component is refused, you sign it, and it is installed.
- [Who repairs what](../examples/repair-manuals.md): four offers, and a host that takes one of them.
- [Why a depot did not install something](../examples/why-not-installed.md): a host that trusts the wrong key.

## Reference

- [The signed catalogue](../features/signed-catalogue.md), [hosted components](../features/hosted-components.md),
  [the shadow and its acceptance](../features/shadow-acceptance.md).
- [Every key of `[hosts]`](../reference/unit-file.md#hosts), [the rules by which a host decides](../reference/rule-catalogue.md#provprovenance).
- [Artifacts](../operations/artifacts.md): libraries in an object store, renewal as a job, publishing through a gateway.
