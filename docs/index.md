---
hide:
  - navigation
  - toc
---

<div class="brand-hero" markdown>

<div class="brand-hero__say" markdown>

<p class="brand-hero__label">Embedded Rust library · no coordinator · no daemon</p>

# A fleet that grows the capabilities it lacks, under rules it can show it kept.

<p class="brand-hero__sub">Mycelium is an embedded library for agent fleets with no coordinator. Generic nodes install signed capabilities when demand goes unmet and re-heal what they declared when a provider dies. Where you configure an enforcement point, it checks authority before work runs and records what it decided; a recorded run replays.</p>

</div>

<div class="brand-hero__see" markdown>

<div class="flow-player" id="home-flow"
     data-flow-renderer="generic"
     data-flow-size="small"
     data-flow-scene="examples/scenes/first-stem-fleet.scene.jsonl"
     data-flow-label="A fleet grows a capability it lacks, and restores it">
<p>On the documentation site an animated diagram plays here. The figure below shows the same steps.</p>
</div>

```mermaid
flowchart LR
  accTitle: A stem fleet grows the capability it lacks, and re-heals it
  accDescr: Three stems share one unit file that asks for two providers of demo/echo. Two elect themselves, install the signed component from the catalogue and serve it. When one stops, the third installs it and the floor of two is met again.
  subgraph c_stems["stems ×3 · one unit file"]
    c_s0(("stem-0"))
    c_s1(("stem-1"))
    c_s2(("stem-2"))
  end
  c_seed(("seed · caller"))
  c_cat[("signed catalogue")]
  c_cat -->|"① publish"| c_s0
  c_cat -->|"① publish"| c_s1
  c_cat -->|"① publish"| c_s2
  c_s0 -->|"② self-elect"| c_s0
  c_cat -->|"③ signed install"| c_s0
  c_cat -->|"③ signed install"| c_s1
  c_s0 -->|"④ serve: gossip"| c_seed
  c_s1 -->|"④ serve: gossip"| c_seed
  c_seed -->|"④ serve: call"| c_s0
  c_s0 -->|"④ serve: answer"| c_seed
  c_s0 -->|"⑤ provider stops"| c_s0
  c_cat -->|"⑥ re-heal: install"| c_s2
  c_s2 -->|"⑥ re-heal: gossip"| c_seed
```

[What you see here, step by step](examples/first-stem-fleet.md)

</div>

</div>

<div class="brand-cards" markdown>

**[Start here](start-here.md)** Watch a fleet grow what it lacks, then run one yourself.

**[The journey](journey/README.md)** Ten short chapters, from shared state to proof, each built on examples.

**[Examples](../examples/README.md)** Every example, by what it shows.

</div>

## By what you want to do

| You want to | Start with |
|---|---|
| Build on the library | [Developer](develop/README.md) |
| Run, watch and repair a fleet | [Operations](operate/README.md) |
| Decide who is in and who may act | [Security](secure/README.md) |
| Show, prove and replay what happened | [Audit](audit/README.md) |
| Check what has been shown, and what has not | [What is proven](operations/what-is-proven.md) |
| Look something up | [Reference](features/README.md) |

Mycelium is a library, not a platform. There is no daemon to run and no control plane: the nodes of your own
application find each other and do the rest. [Why it is built this way](philosophy.md).
