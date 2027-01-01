---
theme: operate
---

# Bring a new version in, and take an old one out

```mermaid
flowchart LR
  accTitle: A new component is tried under another name before it goes live
  accDescr: A publisher signs a proposal. A host installs it under a shadow name, where you can call it and compare. The old version goes on serving everybody. A reviewer accepts, and the new version may now serve under the real name. Then the old one is taken out.
  P["publish,<br/>as a proposal"] --> S(("shadow:<br/>optimize.shadow"))
  S -->|"call it, compare"| R{{"reviewer accepts"}}
  R --> L(("live:<br/>optimize"))
  OLD(("old version")) -.->|"serves until you<br/>take it out"| L
```

## What it is

Components that [stems](../develop/a-fleet-that-grows.md) install live in a library: a directory with the files, and a list. Each
component has one line in the list, which says what it offers and is signed by its publisher. This page is the life of such a component: publish it, try it, accept it, watch it, renew it,
and take it out.

## Why it matters

Riverside has a program that plans the routes of the vans. Somebody improved it, or an agent wrote a new one. Nobody wants to
find out on Saturday morning that the new one sends a van into the river. It should run next to the old one first, see real
questions, and decide nothing.

## When to use it, and when not

- **Use it** for components that stems install: WASM components, and data files such as models.
- **Not** for your own programs. Bring out a new version of those as your platform does it.

## How

### Publish

1. Make a key for the publisher, once, where it will be used: `mycelium-artifact keygen --out publisher.key`. It prints the line
   by which hosts name this key.
2. Name the key in the unit file of each host, in `trusted_publishers`, and say in `publisher_namespaces` what it may provide. A
   key without an entry there provides nothing.
3. Sign and store: `mycelium-artifact publish <description> --library <dir> --key publisher.key`.
4. Let a stem announce the library to the fleet, with `--librarian <manifest>`.

[Artifacts](../operations/artifacts.md) has the description file, libraries in an object store, and the rules for keys.

### Try it in the shadow

Write `proposed = true` in the description. Then a host installs the component under another name, with `.shadow` at the end.
Nobody who looks for the real name finds it. In this example, a second version arrives while the first one serves:

<!-- snippet: examples/coop/src/bin/provisioning.rs#shadow -->
```rust title="examples/coop/src/bin/provisioning.rs"
let proposed = v2_proposed();
assert!(publish_installable(&buffer.agent.kv(), &proposed));
let shadow = CapFilter::new("route", shadow_name("optimize"));
let shadowed = wait_until(40, || !worker.agent.capabilities().resolve(&shadow).is_empty()).await;
assert!(shadowed, "the proposal must load into the shadow lane (route/optimize.shadow)");
assert_eq!(live_optimizers(), vec![incumbent.clone()], "the worker's filter resolves the incumbent only — a shadow is never a provider");
```

Call the shadow by its full name, give it questions you know the answer to, and compare.

### Accept it

Only a reviewer can make it live: a key that the hosts name in `trusted_reviewers`. Make it once, for your fleet:
`mycelium-artifact keygen --out reviewer.key --fleet-ca ca-cert.pem`. To accept, run
`mycelium-artifact accept <library> <ns/name> --key reviewer.key`. A key that was made without `--fleet-ca` must name the
fleet each time, with `--for <ca-cert.pem>`.

<!-- snippet: examples/coop/src/bin/provisioning.rs#accept -->
```rust title="examples/coop/src/bin/provisioning.rs"
// The reviewer accepts (the same catalogue line, co-signed); the operator retires v1.
assert!(publish_installable(&buffer.agent.kv(), &proposed.clone().accepted_by(&reviewer, this_fleet()).expect("a signed proposal")));
assert!(buffer.agent.kv().delete(v1_entry().kv_key()));
let withdrawn = wait_until(20, || worker.agent.capabilities().resolve(&shadow).is_empty()).await;
assert!(withdrawn, "accepted: the shadow is withdrawn");
```

The acceptance of somebody else changes nothing. **You cannot take an acceptance back.** It holds until the line expires. To end
it earlier, take the reviewer or the publisher out of the unit file on each host.

### Put it in the place of the old one

A host keeps what runs. To publish a new line does not stop the old version. Take the old line out of the library, and then stop
or restart the hosts that run the old version, one after another. The next host that fills the gap installs the new one. With a
floor of two or more, and one host at a time, somebody serves all the while.

Any member that kept the old line can offer it again until it expires, and then a host may install the old version. If that must
not happen, take its publisher's key out of the unit files.

### Watch it

- `mycelium_artifact_*` in [the metrics](../operations/metrics.md#artifact-library): installs, failures, and lines that will
  expire.
- Start a stem with `--trace-dir <dir>`. When it stops in order, it writes down for each round why it did or did not
  install. One that is killed writes nothing.
  `mycelium explain <dir>/decisions.jsonl` shows it in words.
- Above a ceiling, the surplus hosts leave by a fixed order, so that not all of them leave at once
  ([which one goes](../features/presence-bands.md#which-host-withdraws-above-a-ceiling)).

### Renew it in time

A line is good for 365 days, unless you said otherwise. After that no host installs from it. What runs goes on running, but when
it stops, it does not come back. Hosts warn 30 days before. Run the same `publish` command again to renew, best from a job every
week. A proposal that was accepted must be accepted again after a renewal.

### Take it out

Remove the line from the library. New installs end at once, and what runs goes on. Then stop it where it runs. Needs that are
left without a provider show up in [`/gateway/diagnose`](diagnosing.md#a-service-is-not-found). A component that only a floor
kept there leaves no need behind, and its absence does not show.

An installed component does not go away because nobody needs it any longer.

### Data files such as models

A model is a file, and a file answers nothing. In the unit file, `[[activation]]` says which command gives it to the program that
uses it, such as Ollama, and how to test that it works. `[[serve]]` then offers the model to callers while it is there
([from a file to a service](../features/declared-activation.md#from-a-placed-file-to-a-service)). These commands run with the
rights of the stem, unless you [confine them](../features/confined-activations.md).

## Limitations

- **Limitation:** a good signature says who published, not that the component is good. The review is yours
  ([shadow and acceptance](../features/shadow-acceptance.md)).
- **Limitation:** there is no step that swaps a running version for a new one. Between stopping the old one and the next install
  there can be a gap ([demand-driven provisioning](../features/demand-provisioning.md#what-it-guarantees-and-what-it-does-not)).
- **Limitation:** two publishing jobs at the same moment on one library can lose a line. Run one at a time
  ([artifacts](../operations/artifacts.md#keys-fleets-and-expiry)).
- **Limitation:** each host judges expiry by its own clock
  ([what is proven: lines expire](../operations/what-is-proven.md#catalogue-line-expires)).

## Examples that show this

- [Three stems install a service](../examples/first-stem-fleet.md#step-3): a signed install, and
  [the second one after a stop](../examples/first-stem-fleet.md#step-6).
- [`provisioning`](../../examples/README.md#the-capability-matrix): the example above, with a false acceptance as well. Run
  `cargo run -p mycelium-coop-examples --features wasm --bin provisioning`.

## Reference

- [Artifacts](../operations/artifacts.md): libraries, keys, and every command.
- [Shadow and acceptance](../features/shadow-acceptance.md), [signed catalogue](../features/signed-catalogue.md),
  [presence bands](../features/presence-bands.md), [the stem](../features/stem.md#building-and-starting-a-stem) and its options.
