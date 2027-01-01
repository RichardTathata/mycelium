# How to read the diagrams

Every example opens with a moving diagram, and all of them use the same few signs. Each diagram below shows some of
them; the text under it says what you see. You need none of this by heart: the caption always says what happens.

Use the buttons under a diagram, or the keys: space plays and stops, the arrow keys go a step back or on, a number
goes to that step, and `[` and `]` change the speed. If your system asks for reduced motion, each step is a still
picture.

| Colour | What it stands for |
|---|---|
| Blue | Layer I: shared state, the gossip key-value store |
| Amber | Layer II: signals |
| Green | Layer III: agreement. Green does not mean "good" |
| Violet | Capabilities, agents and what installs them |
| Teal | Companions: queues, boards, offers, the wiki |
| Grey | The gateway, authority, and everything outside the fleet |
| Pink | Evidence: audit, decisions, replay |
| Red | A refusal or a failure, and nothing else |

No meaning is carried by colour alone: the shape says it too. [Twenty-three things a fleet does](patterns.md) puts the
signs to use.

## The parts

Inside the fleet are nodes, gateways, providers, stores and capabilities; outside it are operators and clients. Marks on a glyph show its state.

<div class="flow-player" id="parts-flow"
     data-flow-renderer="generic"
     data-flow-scene="examples/scenes/legend-parts.scene.jsonl"
     data-flow-label="The parts of a diagram">
<p>On the documentation site an animated diagram plays here. The figure below shows the same steps.</p>
</div>

```mermaid
flowchart LR
  accTitle: The parts of a diagram
  accDescr: Inside the fleet are nodes, gateways, providers, stores and capabilities; outside it are operators and clients. Marks on a glyph show its state.
  subgraph c_fleet["one fleet"]
    c_gw{{"gateway"}}
    c_n(("node"))
    c_p(("provider"))
    c_st[("store")]
  end
  c_op["#gt;_ operator"]
  c_cl["client"]
  c_cap(["demo/echo"])
  c_m1(("suspect"))
  c_m2(("dead"))
  c_m3(("lease"))
  c_m4(("held"))
  c_gw -->|"① inside"| c_n
  c_op -->|"② outside: command"| c_gw
  c_gw -->|"② outside: command"| c_op
  c_cl -->|"② outside: call"| c_gw
  c_gw -->|"② outside: call"| c_p
  c_m1 -->|"③ marks"| c_m1
```

## Sharing state

A write pulses its store and gossips to the other nodes; of two writes the later one wins; a cut link repairs itself by comparing digests.

<div class="flow-player" id="state-flow"
     data-flow-renderer="generic"
     data-flow-scene="examples/scenes/legend-state.scene.jsonl"
     data-flow-label="Sharing state: the gossip KV">
<p>On the documentation site an animated diagram plays here. The figure below shows the same steps.</p>
</div>

```mermaid
flowchart LR
  accTitle: Sharing state: the gossip KV
  accDescr: A write pulses its store and gossips to the other nodes; of two writes the later one wins; a cut link repairs itself by comparing digests.
  c_a(("node a"))
  c_sa[("a's store")]
  c_b(("node b"))
  c_c(("node c"))
  c_w["writer"]
  c_sa -->|"① write, gossip: write"| c_sa
  c_sa -->|"① write, gossip: gossip"| c_b
  c_sa -->|"① write, gossip: gossip"| c_c
  c_c -.-x|"② the later wins (superseded)"| c_b
  c_sa -->|"③ cut and repair: write"| c_sa
  c_sa -->|"③ cut and repair: compare"| c_c
  c_sa -->|"③ cut and repair: gossip"| c_c
  c_sa -->|"④ receipts"| c_a
  c_b -->|"④ receipts"| c_sa
  c_c -.->|"④ receipts (no answer: unknown)"| c_sa
  c_w --x|"⑤ a refusal (refused: frame_too_large)"| c_a
```

## Sending signals

A signal to a scope may pass through other nodes, and only the nodes in scope act on it; a busy node sheds it; a signal to one node floods when there is no direct route.

<div class="flow-player" id="signals-flow"
     data-flow-renderer="generic"
     data-flow-scene="examples/scenes/legend-signals.scene.jsonl"
     data-flow-label="Sending signals: the signal mesh">
<p>On the documentation site an animated diagram plays here. The figure below shows the same steps.</p>
</div>

```mermaid
flowchart LR
  accTitle: Sending signals: the signal mesh
  accDescr: A signal to a scope may pass through other nodes, and only the nodes in scope act on it; a busy node sheds it; a signal to one node floods when there is no direct route.
  subgraph c_crew["group: drivers"]
    c_r2(("node 2"))
    c_t(("node 3"))
  end
  c_e(("sender"))
  c_r1(("node 1"))
  c_e -->|"① a scope"| c_r1
  c_e -->|"① a scope"| c_r2
  c_r1 -->|"① a scope"| c_t
  c_e -.->|"② a busy node (suppressed)"| c_r2
  c_e -->|"③ one node"| c_r1
  c_e -->|"③ one node"| c_r2
  c_r1 -->|"③ one node"| c_t
```

## Agreeing

A proposal goes out as a diamond, votes come back as triangles, and the decision fills each node's slot.

<div class="flow-player" id="agree-flow"
     data-flow-renderer="generic"
     data-flow-scene="examples/scenes/legend-agree.scene.jsonl"
     data-flow-label="Agreeing: consensus">
<p>On the documentation site an animated diagram plays here. The figure below shows the same steps.</p>
</div>

```mermaid
flowchart LR
  accTitle: Agreeing: consensus
  accDescr: A proposal goes out as a diamond, votes come back as triangles, and the decision fills each node's slot.
  c_p(("proposer"))
  c_v0(("voter 1"))
  c_v1(("voter 2"))
  c_q(("rival"))
  c_p -->|"① propose"| c_v0
  c_p -->|"① propose"| c_v1
  c_v0 -->|"② vote"| c_p
  c_v1 -->|"② vote"| c_p
  c_p -->|"③ decide"| c_v0
  c_p -->|"③ decide"| c_v1
  c_q -.-x|"④ too late (superseded)"| c_v1
```

## Growing a capability

A hollow chip is a capability nobody provides; a stem installs the signed component, dashed until its probe passes, and the floor is met.

<div class="flow-player" id="grow-flow"
     data-flow-renderer="generic"
     data-flow-scene="examples/scenes/legend-grow.scene.jsonl"
     data-flow-label="Growing a capability">
<p>On the documentation site an animated diagram plays here. The figure below shows the same steps.</p>
</div>

```mermaid
flowchart LR
  accTitle: Growing a capability
  accDescr: A hollow chip is a capability nobody provides; a stem installs the signed component, dashed until its probe passes, and the floor is met.
  subgraph c_stems["stems"]
    c_s1(("stem 1"))
  end
  c_n(("asks"))
  c_cat[("signed catalogue")]
  c_s2(("stem 2"))
  c_n -->|"① demand"| c_s1
  c_cat -->|"② install"| c_s1
  c_s1 -->|"③ provide"| c_n
```

## Authority and evidence

A call is checked at the gateway and again at the provider, against a mandate with a time window; what was decided is sealed into a chain.

<div class="flow-player" id="authority-flow"
     data-flow-renderer="generic"
     data-flow-scene="examples/scenes/legend-authority.scene.jsonl"
     data-flow-label="Authority and evidence">
<p>On the documentation site an animated diagram plays here. The figure below shows the same steps.</p>
</div>

```mermaid
flowchart LR
  accTitle: Authority and evidence
  accDescr: A call is checked at the gateway and again at the provider, against a mandate with a time window; what was decided is sealed into a chain.
  c_cl["caller"]
  c_gw{{"gateway"}}
  c_p(("provider"))
  c_au[("audit chain")]
  c_tr[("decisions")]
  c_cl -->|"① a call: call"| c_gw
  c_gw -->|"① a call: call"| c_p
  c_p -->|"① a call: answer"| c_gw
  c_p -->|"② the record"| c_au
  c_cl --x|"③ refused: call (refused: mandate_revoked)"| c_gw
  c_gw -->|"③ refused: seal"| c_au
  c_gw -->|"④ a fault shows"| c_tr
```

## Sharing work

Work and facts are tiles that go into a store and come out of it: a queue with stages, a board of facts, offers for a job.

<div class="flow-player" id="work-flow"
     data-flow-renderer="generic"
     data-flow-scene="examples/scenes/legend-work.scene.jsonl"
     data-flow-label="Sharing work: the companions">
<p>On the documentation site an animated diagram plays here. The figure below shows the same steps.</p>
</div>

```mermaid
flowchart LR
  accTitle: Sharing work: the companions
  accDescr: Work and facts are tiles that go into a store and come out of it: a queue with stages, a board of facts, offers for a job.
  c_a(("producer"))
  c_q[("queue")]
  c_bd[("board")]
  c_of[("job")]
  c_w1(("worker 1"))
  c_w2(("worker 2"))
  c_a -->|"① a queue: put in"| c_q
  c_q -->|"① a queue: take out"| c_w1
  c_q -.->|"① a queue: take out (nothing there)"| c_w2
  c_bd -->|"② a board"| c_w1
  c_bd -->|"② a board"| c_w2
  c_w2 -->|"③ offers"| c_of
```
