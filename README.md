# Mycelium

**A fleet that grows the capabilities it lacks, under rules it can show it kept.**

Mycelium is an embedded library for agent fleets with no coordinator. Generic nodes install signed capabilities when demand goes unmet and re-heal what they declared when a provider dies. Where you configure an enforcement point, it checks authority before work runs and records what it decided; a recorded run replays.

It is for teams that run many agents and do not want one of them, or one server, in charge of all.

## What do you want to do?

<!-- router:start -->
- **Build a fleet** → the [Developer pages](docs/develop/README.md) and their [lessons](docs/develop/README.md#lessons-in-order), starting with the [five steps below](#build-a-fleet--five-steps); in Python and without a compiler, [the first hour](docs/develop/first-hour.md).
- **Run a fleet** → the [operator journey](docs/operate/README.md#operator-journey): deploy, then the [checklist before go-live](docs/operate/before-go-live.md), then [watching the fleet](docs/operate/watching-the-fleet.md).
- **See it work** → [four examples](examples/README.md#what-do-you-want-to-see): the mesh ([`conway`](docs/develop/sharing-state.md#examples-that-show-this)) · self-provisioning ([`provisioning_viz`](examples/coop/README.md#browser-showcases)) · governed action ([`procurement_authority`](docs/examples/procurement-authority.md)) · operational insight ([`diagnostics`](docs/examples/diagnostics.md)).
- **Check the evidence** → [`what-is-proven.md`](docs/operations/what-is-proven.md): what CI proves on every merge, what is demonstrated with its bound stated, and what is not yet shown.
<!-- router:end -->

## What it can do

<!-- compass:start -->
| Area | In one line | Learn it |
|---|---|---|
| [Coordination](docs/capabilities.md) | Nodes share state, find each other by what they can do, and vote where only one answer may stand. | [share state](docs/develop/sharing-state.md) · [call a service](docs/develop/service-calls.md) · [agree](docs/develop/agreeing.md) · [share out work](docs/develop/coordinating-work.md) |
| [Tools and agents](docs/capabilities.md) | Agents and tools are found and called by name, from any node. MCP, A2A and the OpenAI form are spoken. | [tools and agents](docs/develop/tools-and-agents.md) · [Python, TypeScript and frameworks](docs/develop/sdks-and-frameworks.md) |
| [Growing](docs/capabilities.md) | A spare node installs a signed component when somebody needs it, and another takes over when it stops. | [a fleet that grows](docs/develop/a-fleet-that-grows.md) |
| [Authority](docs/capabilities.md) | Your rules decide before work runs, at the gateway and again where the work is. A right can be taken back, and work that still uses the old one is refused there. | [decide what an agent may do](docs/guide/20-authorising-actions.md) · [rights that end](docs/guide/21-mandates.md) |
| [Evidence](docs/capabilities.md) | An audit log that shows if it was changed, answers that say how far a write came, and runs that can be played again. | [show what happened](docs/audit/README.md) |
| [Several organisations](docs/capabilities.md) | Two fleets share single services, and stay two fleets. | [federation](docs/guide/17-federation.md) |
| [Without a compiler](docs/capabilities.md) | Download a node, begin from a template, have your file checked before you start, and try faults before they happen. | [the first hour](docs/develop/first-hour.md) · [`doctor`](docs/features/doctor.md) · [`test --faults`](docs/features/test-faults.md) |
<!-- compass:end -->

The [capability map](docs/capabilities.md) has everything, with an example and the limits of each.

## Build a fleet — five steps

<!-- path:start -->
1. **[`first_fleet`](docs/examples/first-fleet.md)** — from the published programs, with no compiler: a spare machine installs a component you signed, because somebody asks for it, and a second one takes over when it stops.
2. **[`fridge_board`](docs/examples/fridge-board.md)** — in a program of your own: three nodes keep one list with nobody in charge of it, and one that was switched off catches up.
3. **[`provisioning`](examples/coop/README.md#04--provisioning--the-flagship)** — work waits while no depot can do it; a depot installs what is missing, the work goes through, and another depot takes over when that one is stopped.
4. **[guide 20](docs/guide/20-authorising-actions.md) with [`authority_drain`](docs/examples/authority-drain.md)** — what an agent may do, checked where the work happens, and stopped when its authority lapses.
5. **[`what-is-proven.md`](docs/operations/what-is-proven.md)** — what CI proves on every merge, what is demonstrated with its bound stated, and what is not yet shown.
<!-- path:end -->

After that, the [lessons](docs/develop/README.md#lessons-in-order) go on in order.

## Try it now

You need Rust. Three nodes in one program keep one list. One is switched off, misses a change, and catches up:

```sh
cargo run --example fridge_board
```

[Three fridges, one list](docs/examples/fridge-board.md) goes through the code. Or start two nodes, and type `set k v` in one and `get k` in the other:

```sh
cargo run -- --port 7946
cargo run -- --port 7947 --peers 127.0.0.1:7946
```

Without Rust, [download a node](docs/guide/installation.md#the-published-node). In a program of your own, [building on Mycelium](docs/guide/building-on-mycelium.md) has the line for your `Cargo.toml`.

## Is it for you?

Mycelium is a library. There is no broker to run, no registry, and no control plane. Each node decides for itself, and the others go on when one of them stops. If the network breaks in two, each half goes on with what it has.

That is **more than you need** if you chain a few calls to a model, if one program hands work to a few others, or if you already run a database or a queue that does the job. It is worth it when many agents work together,
on several machines or several sites, and nobody should be in charge. [Why not LangGraph, Temporal or NATS?](docs/guide/faq.md#why-not-langgraph--temporal--nats--) answers this at more length.

**A node that you have not configured is open.** It is made for trying things out on one machine: it encrypts nothing and trusts every other node. Before others can reach it, go through [the list before you go live](docs/operate/before-go-live.md).

## Find your way

| You want to | Go to |
|---|---|
| find out if this is for you | [Questions](docs/guide/faq.md) |
| understand the words and ideas | [Concepts](docs/guide/00-concepts.md) |
| use it in your project | [Building on Mycelium](docs/guide/building-on-mycelium.md) |
| look through all examples | [Examples](examples/README.md) |
| know what it protects, and what not | [Security](docs/secure/README.md) · [threat model](docs/threat-model.md) |
| use it from Python or TypeScript | [`mycelium-py`](mycelium-py/README.md) · [`mycelium-ts`](mycelium-ts/README.md) |
| decide about a pilot | [the presentation](docs/publications/customer-pitch.html) · [a pilot](docs/operations/customer-pilot.md) |
| all of the documentation | [the map](docs/README.md) |

## The crates

`mycelium` is the whole library. [`mycelium-core`](mycelium-core/) has the shared state and the signals only, with far fewer dependencies, for a small device. The others build on the public interface, and you add those you need:

| Crate | For |
|---|---|
| [`mycelium-wasm-host`](mycelium-wasm-host/README.md) | nodes that install components |
| [`mycelium-tuple-space`](docs/features/tuple-space.md) | work that goes through known stages |
| [`mycelium-blackboard`](docs/features/blackboard.md) | facts on a board that agents pick from |
| [`mycelium-commitment`](mycelium-commitment/README.md) | offers, awards and reports |
| [`mycelium-effects`](docs/features/destination-commit.md) | actions outside that must not happen twice |
| [`mycelium-reason`](docs/features/reason-router.md) | models shared by the fleet |
| [`mycelium-guardrails`](docs/features/guardrails.md) | limits for an agent |
| [`mycelium-wiki`](docs/features/wiki-substrate.md) | knowledge that the fleet keeps in order |
| [`mycelium-agentfacts`](mycelium-agentfacts/README.md) | a signed public description of a node |
| [`mycelium-sim`](docs/features/replay.md) | recording a run and playing it again |

## Research

[![DOI](https://zenodo.org/badge/DOI/10.5281/zenodo.20665238.svg)](https://doi.org/10.5281/zenodo.20665238)

Mycelium puts a published argument into practice. The paper to cite:

R. Nicholson, *"The Coordinator Trap: Structural Scaling Liabilities in Mediated Multi-Agent Architectures and a Substrate-Based Alternative,"* Tathata Systems Ltd, 2026, [doi:10.5281/zenodo.20665238](https://doi.org/10.5281/zenodo.20665238)
(CC BY 4.0). Its results can be repeated at the tag [`paper-submission-v2`](https://github.com/RichardTathata/mycelium/tree/paper-submission-v2).

[The publications](docs/publications/README.md) has three more papers and the order to read them in, and the [research guide](docs/publications/research-guide.md) leads from each claim to the code.
How the project checks its own claims, and the mistakes it found, is in [the analysis](docs/analysis/README.md).

To report a weakness, see [the security policy](SECURITY.md). To help, see [contributing](CONTRIBUTING.md).

## License

Mycelium is released under the [GNU Affero General Public License v3.0](LICENSE) (AGPL-3.0-only).

**Open use:** Any project distributed under a compatible open-source license may use Mycelium freely under the AGPL terms. Network-deployed applications using Mycelium must make their source available to users of that service.

**Commercial embedding:** Organisations that need to embed Mycelium in a proprietary product without the AGPL copyleft obligation can obtain a commercial license. Contact [tathatasystems@proton.me](mailto:tathatasystems@proton.me) to discuss terms.
