---
theme: develop
---

# Let the fleet provide what is missing

```mermaid
flowchart LR
  accTitle: A need with no provider is met by a host that has room
  accDescr: The kitchen declares that it needs scales. Nobody offers them. Two hosts see the need. Host one decides to act, takes the signed component from the library, checks it, and offers the service. Host two sees that the need is met and does nothing.
  K(("kitchen")) -->|"needs garden/weigh"| NEED{{"need, no offer"}}
  NEED --> H1(("host 1<br/>acts"))
  NEED --> H2(("host 2<br/>waits"))
  LIB[("signed library")] -->|"fetch and check"| H1
  H1 -->|"offers garden/weigh"| K
```

## What it is

There are two ways for a service to be there. Either you start a program that has it. Or a program that needs it says so,
and a host with room installs it from a library of signed components. Such a host is called a
[stem](../guide/00-concepts.md#stem). It decides for itself; nobody assigns the work.

## Why it matters

The scales run on a machine at the north garden in Riverside. On Saturday somebody unplugs it to charge a mower. With a
fixed list of who runs what, weighing stops until a person notices. With stems, the offer runs out, the need is still
there, and another machine takes it up.

## When to use it, and when not

- **Use it** when needs change, when machines come and go, or when the loss of a machine should mend itself.
- **Not** when a service belongs to one machine, such as the one with the printer. Put it in that machine's program and
  [offer it](service-calls.md#offer-and-serve).
- **Not** when a service must be there before anybody asks. Then declare [a floor](#keep-some-there-all-the-time).

A stem is a host without a task of its own: it runs what the fleet needs.

| | You start it | A stem installs it |
|---|---|---|
| Who decides that it runs | you | the stem, when it sees a need or a floor that is not reached |
| Where the code comes from | your program | a signed entry in the library, fetched and checked |
| When it ends | with the program | when its check fails, when it is above a ceiling, or when the stem stops |

## How

### Say what you need

<!-- snippet: tests/develop_pages.rs#demand -->
```rust title="tests/develop_pages.rs"
let scales = CapFilter::new("garden", "weigh");
let _need = agent.capabilities().declare_requirement(scales.clone(), Duration::from_secs(30));

// Any node can look at the two sides: who needs it, and who has it.
let mut demand = agent.capabilities().watch_demand(scales);
let now = demand.wait_for(|d| !d.demanding_nodes.is_empty()).await.expect("the node is running").clone();
assert!(now.providers.is_empty(), "one node needs scales, and nobody has any");
```

While a need is open, the node that has it is marked as busy, so that callers who look at the
[mark](events-and-scopes.md#leave-a-busy-node-alone) go elsewhere. Drop the handle when you no longer need it.

`demand_pressure` in the result is the number of nodes that need it, divided by the number that offer it. The library
itself never acts on it. A stem does, and so can your own program.

### Run stems

A stem reads a unit file, which says what it may host and whom it trusts:

<!-- snippet: mycelium-wasm-host/examples/first_stem_fleet.rs#declare -->
```rust title="mycelium-wasm-host/examples/first_stem_fleet.rs"
    let units_toml = format!(
        r#"principal = "stem"

[hosts]
kinds = ["wasm-component"]
trusted_publishers = ["pair:{publisher_hex}"]
publisher_namespaces = {{ "pair:{publisher_hex}" = ["demo/echo"] }}

[[presence]]
ns = "demo"
name = "echo"
min_providers = 2
max_providers = 2

[[requirement]]
ns = "demo"
name = "echo"
"#
    );
```

`publisher_namespaces` says what each publisher may provide. A publisher that is trusted but has no entry there provides
nothing. [The unit-file reference](../reference/unit-file.md) has every field.

Every stem sees the same need. Each one rolls a die before it acts, so that they do not all start at once. It can still
happen that two do; the surplus goes away again if you declared a ceiling.

### Keep some there all the time

`[[presence]]` in the file above is a band: at least `min_providers`, at most `max_providers`, whether or not anybody asks.
Only stems that carry the band in their own file keep it.

### Keep a group at a size

A group can form by itself: every node that offers something joins. You can also ask for a number of members. In this
example five depots could join, and the operator asks for two or three.

The operator describes the group:

<!-- snippet: examples/coop/src/bin/elastic_intent.rs#group -->
```rust title="examples/coop/src/bin/elastic_intent.rs"
// The operator owns the group definition (it gossips to every candidate).
let _grp = operator.agent.capabilities().define_capability_group(
    GROUP,
    CapabilityGroupDef {
        filter: CapFilter::new("rush", "worker"),
        topology_policy: None,
        provides: vec![],
        requires: vec![],
    },
    Duration::from_secs(60),
);
```

and says how many it wants:

<!-- snippet: examples/coop/src/bin/elastic_intent.rs#intent -->
```rust title="examples/coop/src/bin/elastic_intent.rs"
let _ = operator.agent
    .publish_membership_intent(MembershipIntent::new(GROUP, MIN, Some(MAX)));
```

Each candidate runs `start_membership_governor()` and decides for itself whether to join or to leave. The wish holds for
five minutes after it was last published. After that the group is again open to everyone who matches, so publish the wish
again while you mean it.

A group of this kind is not a closed list. Do not use it to decide who may vote; see
[agreement](agreeing.md).

### Reach whoever offers it

`signal_wired_via(filter, kind, payload)` sends [a signal](events-and-scopes.md) to every provider that matches, single
nodes and groups alike. The result says whom it was sent to, or that there was nobody. `watch_wiring` tells you when that
changes.

## Limitations

- **Limitation:** the numbers in a band are a target. For a time there can be more or fewer
  ([presence bands](../features/presence-bands.md#what-it-guarantees-and-what-it-does-not)).
- **Limitation:** a running component is not replaced when a newer one is published. It stays until something withdraws it
  ([demand-driven provisioning](../features/demand-provisioning.md#what-it-guarantees-and-what-it-does-not)).
- **Limitation:** an installed component stays when nobody needs it any longer. Declare a ceiling if that matters
  ([`prov.withdraw`](../reference/rule-catalogue.md#provwithdraw)).
- **Limitation:** a stem installs WASM components and data files such as models, and nothing else
  ([demand-driven provisioning](../features/demand-provisioning.md#what-it-guarantees-and-what-it-does-not)).
- **Limitation:** you cannot say which host takes the work. A host that is allowed to and has room may take it
  ([demand-driven provisioning](../features/demand-provisioning.md#what-it-guarantees-and-what-it-does-not)).
- **Limitation:** an unmet need stays unmet if no stem may host it. Check this before you start, with
  [wire-check](../features/unit-files-and-wire-check.md).

## Examples that show this

- [Three stems install a service](../examples/first-stem-fleet.md#step-2): the need, the choice, the install, and a second
  install [after a stop](../examples/first-stem-fleet.md#step-6).
- [`elastic_intent`](../../examples/coop/src/bin/elastic_intent.rs): the group above. The operator goes away and a member is
  stopped; the size comes back. Run `cargo run -p mycelium-coop-examples --bin elastic_intent`.
- [`mcp_toolgrowth`](../../examples/coop/src/bin/mcp_toolgrowth.rs): an agent needs a tool that nobody has, and the code
  for it arrives. [The co-op's page](../../examples/coop/README.md#09--mcp_toolgrowth) says how to run it.
- <a id="llm-agent"></a>[`llm_agent`](../../examples/llm_agent.rs): three nodes read their offers from unit files, and a
  page in the browser shows needs and offers as you change them. Run
  `MOCK_LLM=1 cargo run --example llm_agent --features metrics` and open <http://localhost:8100>. Without `MOCK_LLM=1` it
  uses a local Ollama model.

## Reference

- [Demand-driven provisioning](../features/demand-provisioning.md), [the stem](../features/stem.md),
  [presence bands](../features/presence-bands.md), [governed membership](../features/governed-membership.md).
- [The unit file](../reference/unit-file.md).
- [Capability lifecycle](../operate/capability-lifecycle.md): the same subject for the person who runs the fleet.
