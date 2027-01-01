# Mycelium — Developer Guide

Use the [capability map](../capabilities.md) to connect this material to other mechanisms, operating guidance and evidence.


> **New here? Read the [FAQ](faq.md) first** — "is this for me?", which primitive
> to use, which example to run, and why-not-X — then come back for the depth below.
>
> **Building a use case *on* Mycelium?** See [Building on Mycelium](building-on-mycelium.md)
> — the integrator contract (dependency, public-API-only rule, reserved KV prefixes,
> invariants, and a copyable `CLAUDE.md` snippet).

**A fleet that grows the capabilities it lacks, under rules it can show it kept.**

Mycelium is an embedded library for agent fleets with no coordinator. Generic nodes install signed capabilities when demand goes unmet and re-heal what they declared when a provider dies. Where you configure an enforcement point, it checks authority before work runs and records what it decided; a recorded run replays.
It is a broker-less embedded Rust library: you embed it directly in your process — there is no
mandatory central daemon or coordinator. Rust embeds directly; Python/TypeScript drive a Rust node through the HTTP gateway embedded in it, and generic hosts use the stem executable ([stem nodes](00-concepts.md#fleet-growth)). Each node is simultaneously a participant in the mesh
and a full peer; the mesh is the registry, the bus, and the scheduler all at once. The map of the
contracts axis behind *authorise*, *account* and *replay*: local decision-making · evidence-aware
capability selection · scoped authority · bounded federation · coordination contracts tested through
deterministic replay (chapters 18–24). The sentence is the project's one description
([`docs/positioning.md`](../positioning.md)).

## Start here — five steps

The canonical developer path: the same five steps are the root README's
[*Build a fleet*](../../README.md#what-do-you-want-to-do) route and the examples page's
[learning path](../../examples/README.md#learning-path).

<!-- path:start -->
1. **[`hello_mesh`](../../examples/hello_mesh.rs)** — two embedded agents share state by gossip: 30 seconds, no setup.
2. **[`hello_capability`](../../examples/hello_capability.rs)** — one node says what it does, another finds it by name and calls it: no registry, no addresses.
3. **[Your first stem fleet](tutorials/01-first-stem-fleet.md)** — generic hosts discover and install a signed echo component, answer a call, and restore a declared provider floor after graceful removal.
4. **[guide 20](20-authorising-actions.md) with [`authority_drain`](../../examples/authority_drain.rs)** — what an agent may do, checked where the work happens, and stopped when its authority lapses.
5. **[`what-is-proven.md`](../operations/what-is-proven.md)** — what CI proves on every merge, what is demonstrated with its bound stated, and what is not yet shown.
<!-- path:end -->

**Learn the newer surfaces:** [seven developer tutorials](tutorials/README.md) — stem fleets,
declarations, shadow acceptance, authority boundaries, replay, and declared versus observed, and the first hour from the published node.

## Design philosophy

Most distributed systems treat consistency as the default and availability as
the thing you sacrifice during a partition. Mycelium inverts this. Eventual
consistency is the default substrate — fast, partition-tolerant, no coordinator
required. Quorum agreement is an opt-in overlay you reach for only where your
application actually needs it. You pay for guarantees only where they matter.

This is what [ROADMAP.md](../../ROADMAP.md) calls **The Structural Inversion**:

> _"Rather than building eventual consistency on top of consensus, build
> consensus on top of eventual consistency. The gossip substrate is always
> available; the consistency overlay is available when you need it."_

The second principle is biological. Signals propagate like hormones in a
circulatory system — epidemically, without routing tables, without a
dispatcher. Each node holds a `Boundary` (its receptor set) that decides
whether it *acts* on a signal; forwarding is always unconditional. Opacity,
load-shedding, and demand pressure all emerge from the same mechanism: nodes
write to their own `sys/load/` prefix, and anything scanning that prefix sees
a consistent picture without any coordination. See
[docs/philosophy.md](../philosophy.md) for the full argument.

The third principle is substrate unity: every higher-layer feature — capability
advertisements, consensus ballots, audit records, tool registrations — is
stored as a key in the gossip KV store. There is one substrate, not a stack of
separate systems. This means any node can inspect any layer's state, and the
anti-entropy mechanism that heals KV partitions also heals capability routing
and consensus voting. The one deliberate exception is durable *evidence*: the
action-evidence journal (v2.6.0) is node-local and never gossiped, and only a
hash-bearing reference to each record travels the shared medium — see
[chapter 20](20-authorising-actions.md).

---

## Layers

The library is built in three layers, each complete and useful on its own:

```mermaid
graph TD
    A["Layer I — Gossip KV<br/>Eventual-consistent shared state<br/>LWW · HLC · anti-entropy · tombstones"] --> B
    B["Layer II — Signal Mesh<br/>Ephemeral scoped events<br/>Admission boundaries · opacity composition"] --> C
    C["Layer III — Consensus<br/>Epidemic group voting<br/>consistent_set · append · distributed_lock"]
    D["Capability System<br/>Broker-less service discovery<br/>advertise · resolve · demand · locality ranking"] --> E
    E["Application Patterns<br/>Skills · MCP Tools · Pipelines · A2A interop"]
    A --> D
    B --> D
    C --> D
    D --> E

    style A fill:#1a2744,color:#93c5fd
    style B fill:#1a2d1a,color:#86efac
    style C fill:#2d1a1a,color:#fca5a5
    style D fill:#2d2414,color:#fcd34d
    style E fill:#1a1a2d,color:#c4b5fd
```

**Layer I** gives every node an eventually-consistent view of the cluster's
key-value state — no Zookeeper, no etcd, no Redis. Any node can write; every
node converges. HLC timestamps preserve causal ordering under clock skew.

**Layer II** adds ephemeral events that propagate epidemically. Each node
declares a `Boundary` — its admission rules — so a node *admits* only the
signals relevant to it. Admission is scoped; forwarding is not: a scoped signal
still floods the mesh so it reaches its targets, and a boundary is not a
confidentiality control (see the runtime invariants on
[unconditional forwarding](../wiki/dev/architecture/runtime-invariants.md)).

**Layer III** adds quorum agreement on top of the eventual-consistency
substrate — value-bound votes, leased commits, a fencing token. It is *agreement
under a stated profile*, not "strong consistency" in the textbook sense: the quorum
is derived from the members a node observes, so using it for an exclusive effect
means running the supported profile in the
[threat model](../threat-model.md#7-safety-sensitive-agreement-the-supported-profile)
and fencing at the resource. `consistent_set`, `append`, `distributed_lock`, and `elect_leader`
are opt-in overlays, not the default. Pay for consistency only where you need it.

**The capability system** is the connective tissue: nodes advertise what they
provide (`ns/name` pairs with structured attributes), and any node can resolve
providers at call time — with locality ranking, demand pressure, and emergent
group formation — without knowing addresses in advance.

> **Note on layer numbering.** This guide uses three layers (I, II, III) for
> clarity. [ROADMAP.md](../../ROADMAP.md) describes five numbered layers (1–5)
> plus the opt-in overlay and capability subsystem as distinct sections.
> Layers 3–5 in ROADMAP correspond to the application patterns in chapters
> 05–08 here. Both descriptions are correct; the guide simplifies for
> newcomers.

Five application patterns build on this substrate:

| Pattern | What it does | Guide chapter |
|---------|-------------|---------------|
| Skills | LLM agents as mesh nodes; TOML manifests; skill→skill composition | [give agents tools, and let agents call each other](../develop/tools-and-agents.md) |
| MCP Tool Discovery | LLM discovers tools dynamically from the KV store; zero-restart addition | [give agents tools, and let agents call each other](../develop/tools-and-agents.md) |
| Fluid Pipelines | Fixed worker pool flows to the deepest tuple-space stage (pull, canonical); coordinator-dispatch baseline retained as `PIPELINE_MODE=push` | [07-pipelines.md](07-pipelines.md) |
| A2A Interop | LangChain / AutoGen agents discover Mycelium skills via `/.well-known/agent-card.json` | [give agents tools, and let agents call each other](../develop/tools-and-agents.md) |
| TupleSpace (companion crate) | Pull-based pipeline buffer: workers `take()` when ready, WAL durability, primary/secondary failover driven by capability evaporation. Built entirely on the public API — see the [`mycelium-tuple-space/`](../../mycelium-tuple-space/) crate docs; integration scenario 13 is the runnable reference | [07-pipelines.md](07-pipelines.md) (lanes + How It Works) |
| Blackboard (companion crate) | Shared working memory: many agents `read` facts non-destructively (`rd`), a finite fact is `claim`ed by exactly one by *content* predicate (`in`) — competitive, exactly-once, with primary/secondary failover. The content-routed sibling of the tuple space, on the public API — see the [`mycelium-blackboard/`](../../mycelium-blackboard/) crate docs + the `microgrid` example | [00-concepts.md](00-concepts.md) ("tuple space vs. blackboard") |

---

## Example portfolio

**The canonical index lives at [`examples/README.md`](../../examples/README.md)** — every
example with what-it-demonstrates and the run command, plus the shared setup. Two entries that
live outside `examples/` and are easy to miss:

| Example | What it's for |
|---|---|
| [`mycelium-blackboard/examples/microgrid`](../../mycelium-blackboard/examples/microgrid.rs) | the blackboard **`rd`/`in`** split — shared reads, competitive exactly-once claims (a finite-resource co-op) |
| overlay scenarios (`tests/overlay/`) | task auction / leader election / shared log against a real 3-node cluster (`make test-overlay`) |

## Chapters

> **In a hurry?** The [Cookbook](../develop/building-on-it.md) answers "how do I…?" task by task
> (embed, advertise a capability, build a skill, call across nodes, federate,
> ship an artifact, scale), each pointing at a runnable demo. Operators: see
> [docs/operations/](../operations/).

| # | Concept | Runnable example | Time |
|---|---------|-----------------|------|
| [00](00-concepts.md) | **Concepts & vocabulary** — Capability vs Skill vs A2A/MCP/AgentFacts; native model vs edge standards. **Read first.** | — | 5 min |
| [share state between nodes](../develop/sharing-state.md) | Gossip KV — shared state without a broker | `cargo run --example conway` | 30 s |
| [call a service by what it does](../develop/service-calls.md) | Capability discovery — find nodes by what they do | `cargo run --example hello_capability` | 30 s |
| [send an event to the nodes it concerns](../develop/events-and-scopes.md) | Signal mesh — ephemeral scoped events | `cargo run -p mycelium-coop-examples --bin mailbox_llm` | 30 s |
| [agree where only one answer may stand](../develop/agreeing.md) | Consensus overlay — quorum agreement on demand, and its supported profile | overlay scenarios in `three_node_demo` | 2 min |
| [give agents tools, and let agents call each other](../develop/tools-and-agents.md) | Skills — LLM agents on the mesh | `cd examples/community && ./demo.sh` | 5 min |
| [give agents tools, and let agents call each other](../develop/tools-and-agents.md) | MCP tool discovery — LLM finds tools dynamically | `./examples/chat/demo.sh` | 5 min |
| [07](07-pipelines.md) | Fluid pipelines — Agentic Flow Networks | `docker compose up --scale worker=10` | 3 min |
| [give agents tools, and let agents call each other](../develop/tools-and-agents.md) | A2A interop — LangChain / AutoGen integration | `python langchain_agent.py` | 3 min |
| [09](09-security.md) | Security & compliance — mTLS, Ed25519, signed KV, RBAC + OAuth2 gateway ACLs, OIDC SSO, tamper-evident audit, data-at-rest/egress, hot key rotation | `--features tls` / `compliance` | — |
| [use Python, TypeScript or an agent framework](../develop/sdks-and-frameworks.md) | Language bridges — Python and TypeScript SDKs | `pip install mycelium-py` | 5 min |
| [work with what others say](../develop/meaning-and-knowledge.md) | Semantic coordination — schema versioning, payload schemas, sender auth | `cargo run --example semantic_coordination` | 5 min |
| [keep a log, and change its format later](../develop/logs-and-schemas.md) | Schema lifecycle — publish, conflict detection, CI gate, versioning | `agent.schemas().publish_schema(...)` | 10 min |
| [who is in the fleet, and who talks to whom](../operate/membership-and-topology.md) | Cluster topology — seeds, partial mesh, sizing, partition recovery | — | 10 min |
| [14](14-patterns-and-pitfalls.md) | **Patterns & pitfalls** — the right way vs the anti-pattern, grounded in the coop examples (with the *why*) | the [coop suite](../../examples/coop/) | 10 min |
| [use Python, TypeScript or an agent framework](../develop/sdks-and-frameworks.md) | **Reasoning & LangGraph** — LangGraph *on* Mycelium: routed inference (with the OpenAI-compatible endpoint any client can point at), fleet traces, the checkpointer, and the deploy/reheal flagship (a model that follows its thread across node death) | the [`examples/langgraph/`](../../examples/langgraph/) ladder | 15 min |
| [16](16-guardrails.md) | **Guardrails** — structural, coordinator-free guardrails: *what an agent may do*, the three strength tiers (hard-prevention / self-imposed / transition), the policy API, and proving a guardrail fired from the tamper-evident chain | `cargo run -p mycelium-guardrails --features compliance --example guardrail_wedge` | 12 min |
| [17](17-federation.md) | **Federation — two edges, kept apart.** *Part 1, public discovery:* self-certified AgentFacts anyone may pull, where trust is the fetcher's decision. *Part 2, federated domains:* who may invoke what between named partners — credentials bound to one export, filtered catalogues, budgets, partition and reconnect. The rule that separates them, and the invariant that federation **never joins the transports** | `cargo run -p mycelium-coop-examples --bin federation_facts` | 12 min |
| [18](18-contracts-and-receipts.md) | **Contracts & receipts** — what an acknowledgement actually proves: the four rungs, why `Buffered` is not a softer `OnDisk`, operation identity and the retry rule, and why a timeout is `DeliveryUnknown` rather than a failure | `cargo run --example receipt_ladder` | 12 min |
| [19](19-replay-and-simulation.md) | **Replay & simulation** — turning "it failed on the third run yesterday" into a file: why a seed is not a reproduction artefact, the nine choice kinds, exact vs scenario replay, and the witness that lets a bundle prove its own failure | `cargo run -p mycelium-sim --example replay_a_bundle` | 12 min |
| [20](20-authorising-actions.md) | **Authorising actions at gateway, provider and resource** — a preflight before dispatch with your own policy engine: three verdicts and why indeterminate is never permit, the envelope the enforcement point assembles from verified facts, the evidence journal, and what a gateway check can and cannot promise | `ReferenceEvaluator` + `with_evidence_journal` | 15 min |
| [21](21-mandates.md) | **Mandates** — is the caller still the one who was appointed? The decisive invariant, why a superseded mandate is *not* a conflict (the retry loop would launder the revocation), the fence as one transaction rather than two operations, and history inherited as history rather than as conclusions | `cargo run -p mycelium-wiki --example curator_handover --features git-store` | 12 min |
| [keep the fleet from overreacting](../operate/stability-and-control.md) | **Stability & control** — deciding when *not* to act: why an isolated node is uncertain rather than fresh, the five action classes split by which mistake costs more, the four-rung profile ladder, and why a right cannot be soft state | `cargo run --example control_envelope_viz` | 15 min |
| [work with what others say](../develop/meaning-and-knowledge.md) | **Knowledge** — keeping disagreement instead of resolving it: why judging is split from recording, why a self-assessment cannot count, the four verdicts (and why *we do not know* is not *we looked and it is bad*), and standing | `make gate-knowledge` | 12 min |
| [24](24-commitments.md) | **Commitments — the contract net** — the third coordination model beside chapter 14's tuple space and blackboard: routing by *negotiation*, why an award is a receipt-bearing operation rather than a write, and why a pure award rule lets an award be checked rather than trusted | `cargo run -p mycelium-commitment --example redistribution_cn` | 12 min |
| [Artifacts & deploy](../operations/artifacts.md#solutiondev--authoring--publishing-an-artifact) | **Deploying & installing artifacts** — publish to the gossip catalogue, then a node **discovers → pulls the bytes over the mesh → verifies provenance → installs** (surviving the publisher's death). Dev walkthrough + full API live in operations (no separate chapter) | `cargo run -p mycelium-coop-examples --features wasm --bin catalog` | 10 min |
| [Deprecations](deprecations.md) | **What is on the way out, and what to do about it** — the adopter-facing half of the `3.0.0` removal ledger: the replacement for each entry, the migration, and whether the compiler will warn you (mostly it will not). Nothing listed is removed on 2.x | — | 6 min |
| [Error handling](../develop/building-on-it.md) | Error type taxonomy, recoverability, propagation strategy | — | — |
| [Agentic control plane](../develop/one-picture.md) | **The enterprise control-plane mapping** — which slot Mycelium fills beside a deterministic workflow engine (Temporal-class): the five pillars, what ships vs. what the adopter owns, adoption triggers | — | 8 min |

Read chapters 01–04 to build the mental model. Jump to 05–08 for the application
pattern that matches your use case. Chapter 09 covers the security and compliance
story; chapter 10 covers using Mycelium from Python or TypeScript.

---

## Quick orientation

```rust
// Every node is a GossipAgent — embed one in any Rust process
let agent = Arc::new(GossipAgent::new(node_id, config));
agent.start().await?;

// Layer I — shared state
agent.kv().set("my/key", Bytes::from("value"));
let val = agent.kv().get("my/key");

// Layer II — events
agent.mesh().signal_rx(signal_kind::INVOKE);  // returns mpsc::Receiver<Signal>
agent.mesh().emit(signal_kind::INVOKE, SignalScope::Group("nlp".into()), payload);

// Layer III — quorum agreement (opt-in)
agent.consensus().consistent_set("seq/counter", &b"1"[..]).await?;

// Capability system — discovery
let cap = agent.capabilities().advertise_capability(Capability::new("llm", "inference"), Duration::from_secs(60));
let providers = agent.capabilities().resolve(&CapFilter::new("llm", "inference"));
```

See the [main README](../../README.md) for the full API surface and
[ROADMAP.md](../../ROADMAP.md) for the architecture rationale and design
decisions.

---

## Glossary

### Groups — two distinct concepts

The word "group" appears in two unrelated APIs. They are independent mechanisms:

| | Signal groups | Capability groups |
|---|---|---|
| **API** | `agent.mesh().join_group(name)` | `agent.capabilities().define_capability_group(name, def, interval)` |
| **Controls** | **Routing** — `SignalScope::Group(name)` delivers only to members | **Discovery** — nodes self-join when their capabilities match the group's filter |
| **Membership** | Explicit: you call `join_group` / `leave_group` | Emergent: each node independently evaluates the `CapabilityGroupDef` filter against its own capabilities |
| **KV namespace** | `grp/{group}/{node}` | `cap-group/{group}` (definition) + `gcap/{group}/...` (projected capabilities) |
| **Use case** | Scoping a signal to a runtime-defined subset of nodes | Making a set of nodes with matching capabilities visible as a wiring target |

A node can be a member of both a signal group and a capability group with the same name — they are stored and evaluated independently.
