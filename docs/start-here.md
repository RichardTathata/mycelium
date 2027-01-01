# Start here

A fleet made with Mycelium grows a capability that it lacks. Somebody asks for it, a generic node installs the signed
component, and when that node stops another one takes over. Nobody gives the order.

## 1. Watch it

A seed library wants one small service that always answers. Nobody chooses which machine runs it.

<div class="flow-player" id="start-flow"
     data-flow-renderer="generic"
     data-flow-scene="examples/scenes/first-stem-fleet.scene.jsonl"
     data-flow-label="A fleet grows a capability it lacks, and restores it">
<p>On the documentation site an animated diagram plays here. The figure below shows the same six steps.</p>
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

[The example's page](examples/first-stem-fleet.md) shows the code of each step, and
[how to read the diagrams](examples/reading-the-diagrams.md) explains the signs.

## 2. Run it

Choose one:

- **You have no Rust toolchain.** [The first hour](guide/tutorials/07-the-first-hour.md) uses the published program:
  a project in your language, a call that is refused, a grant, and a lost answer that is recovered.
- **You have Rust.** From a copy of the repository:

  ```bash
  cargo run -p mycelium-wasm-host --example first_stem_fleet
  ```

  Four lines that begin with `PASS:` tell you that the fleet installed the component, answered a call, and restored
  what it lost. [Installation](guide/installation.md) lists what you need.

## 3. Go on

[The journey](journey/README.md) takes you through the rest in ten chapters. If you are here for one thing only, go
to [Developer](develop/README.md), [Operations](operate/README.md), [Security](secure/README.md) or
[Audit](audit/README.md).
