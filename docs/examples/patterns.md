# Twenty-three things a fleet does

Each diagram below shows one thing that Mycelium does, without a program around it. Every example is made of these.
[How to read the diagrams](reading-the-diagrams.md) explains the signs.

## Share state

### Two writes, and the later one wins

Two nodes write the same key at nearly the same time. Both writes travel, the one with the later stamp stays, and every node ends with the same value.

<div class="flow-player" id="p1-flow"
     data-flow-renderer="generic"
     data-flow-scene="examples/scenes/p01-write-and-converge.scene.jsonl"
     data-flow-label="Two writes, and the later one wins">
<p>On the documentation site an animated diagram plays here. The figure below shows the same steps.</p>
</div>

```mermaid
flowchart LR
  accTitle: Two writes, and the later one wins
  accDescr: Two nodes write the same key at nearly the same time. Both writes travel, the one with the later stamp stays, and every node ends with the same value.
  c_a(("fridge 1"))
  c_b(("fridge 2"))
  c_c(("fridge 3"))
  c_a -->|"① write"| c_a
  c_a -->|"② gossip"| c_b
  c_b -->|"② gossip"| c_c
  c_a -->|"③ two at once"| c_a
  c_c -->|"③ two at once"| c_c
  c_c -->|"④ the later wins"| c_b
  c_a -.-x|"④ the later wins (superseded)"| c_b
  c_b -->|"⑤ the same"| c_a
```

### A node that missed something catches up

A node is cut off and misses writes. When the link is back, the two compare short digests, and only what differs travels.

<div class="flow-player" id="p2-flow"
     data-flow-renderer="generic"
     data-flow-scene="examples/scenes/p02-repair.scene.jsonl"
     data-flow-label="A node that missed something catches up">
<p>On the documentation site an animated diagram plays here. The figure below shows the same steps.</p>
</div>

```mermaid
flowchart LR
  accTitle: A node that missed something catches up
  accDescr: A node is cut off and misses writes. When the link is back, the two compare short digests, and only what differs travels.
  c_a(("fridge 1"))
  c_sa[("its state")]
  c_b(("fridge 2"))
  c_sb[("its state")]
  c_b -->|"① cut off"| c_b
  c_a -->|"② a missed write"| c_a
  c_a -->|"③ compare"| c_b
  c_a -->|"④ only the gap"| c_b
```

### An entry that fades when nobody renews it

A node declares something for a limited time and renews it while it lives. When the node stops, the entry fades, and a reader acts on its absence.

<div class="flow-player" id="p3-flow"
     data-flow-renderer="generic"
     data-flow-scene="examples/scenes/p03-fade-away.scene.jsonl"
     data-flow-label="An entry that fades when nobody renews it">
<p>On the documentation site an animated diagram plays here. The figure below shows the same steps.</p>
</div>

```mermaid
flowchart LR
  accTitle: An entry that fades when nobody renews it
  accDescr: A node declares something for a limited time and renews it while it lives. When the node stops, the entry fades, and a reader acts on its absence.
  c_o(("volunteer"))
  c_e[("on duty")]
  c_r(("kitchen"))
  c_e -->|"① declare"| c_e
  c_o -->|"② renew"| c_e
  c_o -->|"③ stop"| c_o
  c_e -.->|"④ faded (nothing there)"| c_r
```

## Signal

### A signal for a group, and only its members act

A signal for one group goes to the members that the sender knows, and to a few other nodes that help to spread it. Only members act on it.

<div class="flow-player" id="p4-flow"
     data-flow-renderer="generic"
     data-flow-scene="examples/scenes/p04-a-signal-and-its-scope.scene.jsonl"
     data-flow-label="A signal for a group, and only its members act">
<p>On the documentation site an animated diagram plays here. The figure below shows the same steps.</p>
</div>

```mermaid
flowchart LR
  accTitle: A signal for a group, and only its members act
  accDescr: A signal for one group goes to the members that the sender knows, and to a few other nodes that help to spread it. Only members act on it.
  subgraph c_g["group: drivers"]
    c_d1(("driver 1"))
    c_d2(("driver 2"))
  end
  c_e(("hub"))
  c_n1(("depot 1"))
  c_n2(("depot 2"))
  c_e -->|"① send"| c_n1
  c_e -->|"① send"| c_n2
  c_n1 -->|"② pass it on"| c_d1
  c_n2 -->|"② pass it on"| c_d2
  c_d1 -->|"③ act"| c_n1
```

### A signal for one node, with and without a direct way

A signal for one node takes the direct way. Where there is none, it goes through every node, and only the one it names acts.

<div class="flow-player" id="p5-flow"
     data-flow-renderer="generic"
     data-flow-scene="examples/scenes/p05-to-one-node.scene.jsonl"
     data-flow-label="A signal for one node, with and without a direct way">
<p>On the documentation site an animated diagram plays here. The figure below shows the same steps.</p>
</div>

```mermaid
flowchart LR
  accTitle: A signal for one node, with and without a direct way
  accDescr: A signal for one node takes the direct way. Where there is none, it goes through every node, and only the one it names acts.
  c_e(("hub"))
  c_r1(("depot 1"))
  c_r2(("depot 2"))
  c_t(("depot 3"))
  c_e -->|"① the direct way"| c_t
  c_e -->|"② no direct way"| c_e
  c_e -->|"③ through the others"| c_r1
  c_e -->|"③ through the others"| c_r2
  c_r1 -->|"③ through the others"| c_t
  c_r2 -.-x|"④ it ends there (superseded)"| c_t
```

### Work finds the node that is not busy

A node that fills up says so and turns new work away. The others see it and send elsewhere, with no router in between.

<div class="flow-player" id="p6-flow"
     data-flow-renderer="generic"
     data-flow-scene="examples/scenes/p06-busy-nodes.scene.jsonl"
     data-flow-label="Work finds the node that is not busy">
<p>On the documentation site an animated diagram plays here. The figure below shows the same steps.</p>
</div>

```mermaid
flowchart LR
  accTitle: Work finds the node that is not busy
  accDescr: A node that fills up says so and turns new work away. The others see it and send elsewhere, with no router in between.
  c_e(("hub"))
  c_a(("depot 1"))
  c_b(("depot 2"))
  c_e -->|"① filling up"| c_a
  c_a -->|"② say so: gossip"| c_e
  c_e -.->|"② say so: signal (suppressed)"| c_a
  c_e -->|"③ go elsewhere"| c_b
  c_a -->|"④ even again"| c_e
```

### A node joins, and another is missed

A new node shows its certificate to one member and is soon known to all. A node that stops answering is first suspected, then held for dead. A removed one is turned away.

<div class="flow-player" id="p7-flow"
     data-flow-renderer="generic"
     data-flow-scene="examples/scenes/p07-joining-and-failing.scene.jsonl"
     data-flow-label="A node joins, and another is missed">
<p>On the documentation site an animated diagram plays here. The figure below shows the same steps.</p>
</div>

```mermaid
flowchart LR
  accTitle: A node joins, and another is missed
  accDescr: A new node shows its certificate to one member and is soon known to all. A node that stops answering is first suspected, then held for dead. A removed one is turned away.
  c_a(("node 1"))
  c_b(("node 2"))
  c_c(("node 3"))
  c_n(("newcomer"))
  c_n -->|"① join"| c_a
  c_a -->|"② known to all"| c_b
  c_a -->|"② known to all"| c_c
  c_a -.->|"③ suspected (no answer: unknown)"| c_c
  c_b -.->|"③ suspected (no answer: unknown)"| c_c
  c_a -->|"④ dead"| c_b
  c_n --x|"⑤ removed (refused: sender_removed)"| c_a
```

## Agree

### Three nodes agree on one value

One node proposes a value, the others vote, and with a majority it is decided for everybody.

<div class="flow-player" id="p8-flow"
     data-flow-renderer="generic"
     data-flow-scene="examples/scenes/p08-agree-on-one-value.scene.jsonl"
     data-flow-label="Three nodes agree on one value">
<p>On the documentation site an animated diagram plays here. The figure below shows the same steps.</p>
</div>

```mermaid
flowchart LR
  accTitle: Three nodes agree on one value
  accDescr: One node proposes a value, the others vote, and with a majority it is decided for everybody.
  c_p(("proposer"))
  c_v1(("voter 1"))
  c_v2(("voter 2"))
  c_p -->|"① propose"| c_v1
  c_p -->|"① propose"| c_v2
  c_v1 -->|"② remember, then vote"| c_p
  c_p -->|"③ a majority"| c_p
  c_p -->|"④ decide"| c_v1
  c_p -->|"④ decide"| c_v2
  c_v2 -.-x|"⑤ too late (superseded)"| c_v1
```

### One owner at a time, for a limited time

Two nodes want the same lock. One gets it for a while, and when it stops, the lock runs out and the other gets it.

<div class="flow-player" id="p9-flow"
     data-flow-renderer="generic"
     data-flow-scene="examples/scenes/p09-one-owner-for-a-while.scene.jsonl"
     data-flow-label="One owner at a time, for a limited time">
<p>On the documentation site an animated diagram plays here. The figure below shows the same steps.</p>
</div>

```mermaid
flowchart LR
  accTitle: One owner at a time, for a limited time
  accDescr: Two nodes want the same lock. One gets it for a while, and when it stops, the lock runs out and the other gets it.
  c_a(("van 1"))
  c_b(("van 2"))
  c_l[("lock/{name}")]
  c_a -->|"① both ask"| c_l
  c_b -.-x|"① both ask (superseded)"| c_l
  c_a -->|"② one holds it"| c_a
  c_a -->|"③ it stops"| c_a
  c_l -->|"④ it runs out"| c_l
  c_b -->|"⑤ the next one"| c_l
```

## Know how far it got

### An answer says how far a write got

A write is answered in steps: applied here, on this disk, on other nodes, committed at its destination. When no answer comes, the outcome is unknown.

<div class="flow-player" id="p10-flow"
     data-flow-renderer="generic"
     data-flow-scene="examples/scenes/p10-what-an-answer-proves.scene.jsonl"
     data-flow-label="An answer says how far a write got">
<p>On the documentation site an animated diagram plays here. The figure below shows the same steps.</p>
</div>

```mermaid
flowchart LR
  accTitle: An answer says how far a write got
  accDescr: A write is answered in steps: applied here, on this disk, on other nodes, committed at its destination. When no answer comes, the outcome is unknown.
  c_c(("pledge desk"))
  c_d[("its disk")]
  c_r1(("copy 1"))
  c_r2(("copy 2"))
  c_x[("the ledger")]
  c_c -->|"① applied: write"| c_c
  c_d -->|"① applied: answer"| c_c
  c_c -->|"② on disk: put in"| c_d
  c_d -->|"② on disk: answer"| c_c
  c_d -->|"③ on other nodes: gossip"| c_r1
  c_d -->|"③ on other nodes: gossip"| c_r2
  c_r1 -->|"③ on other nodes: answer"| c_d
  c_r2 -->|"③ on other nodes: answer"| c_d
  c_r1 -->|"④ at its destination: put in"| c_x
  c_x -->|"④ at its destination: answer"| c_r1
  c_r2 -.->|"⑤ no answer (no answer: unknown)"| c_d
```

## Grow capabilities

### Find who can do something, not where it is

Nodes say what they can do. Who needs something describes it, and the nodes that match are found by name.

<div class="flow-player" id="p11-flow"
     data-flow-renderer="generic"
     data-flow-scene="examples/scenes/p11-find-who-can.scene.jsonl"
     data-flow-label="Find who can do something, not where it is">
<p>On the documentation site an animated diagram plays here. The figure below shows the same steps.</p>
</div>

```mermaid
flowchart LR
  accTitle: Find who can do something, not where it is
  accDescr: Nodes say what they can do. Who needs something describes it, and the nodes that match are found by name.
  c_q(("kitchen"))
  c_p1(("node 1"))
  c_p2(("node 2"))
  c_p3(("node 3"))
  c_p1 -->|"① say it"| c_q
  c_p2 -->|"① say it"| c_q
  c_q -->|"② ask for it"| c_q
  c_p2 -->|"③ it matches"| c_p2
  c_q -->|"④ call one: call"| c_p1
  c_p1 -->|"④ call one: answer"| c_q
```

### A fleet installs what it lacks

Something is asked for that nobody provides. A generic node takes the job, installs the signed component and provides it.

<div class="flow-player" id="p12-flow"
     data-flow-renderer="generic"
     data-flow-scene="examples/scenes/p12-grow-what-is-missing.scene.jsonl"
     data-flow-label="A fleet installs what it lacks">
<p>On the documentation site an animated diagram plays here. The figure below shows the same steps.</p>
</div>

```mermaid
flowchart LR
  accTitle: A fleet installs what it lacks
  accDescr: Something is asked for that nobody provides. A generic node takes the job, installs the signed component and provides it.
  c_q(("asks"))
  c_c[("signed catalogue")]
  c_s1(("stem 1"))
  c_s2(("stem 2"))
  c_q -->|"① missing"| c_s1
  c_s1 -->|"② take the job"| c_s1
  c_c -->|"③ check, install"| c_s1
  c_s1 -->|"④ provide"| c_q
```

### A provider stops, and another takes its place

The fleet keeps two providers of a capability. One stops, the count falls below the floor, and a third node fills the gap.

<div class="flow-player" id="p13-flow"
     data-flow-renderer="generic"
     data-flow-scene="examples/scenes/p13-restore-the-floor.scene.jsonl"
     data-flow-label="A provider stops, and another takes its place">
<p>On the documentation site an animated diagram plays here. The figure below shows the same steps.</p>
</div>

```mermaid
flowchart LR
  accTitle: A provider stops, and another takes its place
  accDescr: The fleet keeps two providers of a capability. One stops, the count falls below the floor, and a third node fills the gap.
  subgraph c_g["stems"]
    c_s1(("stem 1"))
    c_s2(("stem 2"))
    c_s3(("stem 3"))
  end
  c_c[("signed catalogue")]
  c_s1 -->|"① enough"| c_s2
  c_s1 -->|"② one stops"| c_s1
  c_c -->|"③ below the floor"| c_s3
  c_s3 -->|"④ two again"| c_s2
```

## Act with leave

### A call is checked twice before the work runs

The gateway asks who is calling and whether it may. The provider asks again, where the work happens. A call without leave is refused before anything runs.

<div class="flow-player" id="p14-flow"
     data-flow-renderer="generic"
     data-flow-scene="examples/scenes/p14-may-it-do-this.scene.jsonl"
     data-flow-label="A call is checked twice before the work runs">
<p>On the documentation site an animated diagram plays here. The figure below shows the same steps.</p>
</div>

```mermaid
flowchart LR
  accTitle: A call is checked twice before the work runs
  accDescr: The gateway asks who is calling and whether it may. The provider asks again, where the work happens. A call without leave is refused before anything runs.
  c_cl["agent"]
  c_gw{{"gateway"}}
  c_p(("provider"))
  c_cl -->|"① who is it"| c_gw
  c_gw -->|"② may it"| c_p
  c_p -->|"③ asked again"| c_gw
  c_gw -->|"③ asked again"| c_cl
  c_cl --x|"④ not allowed (refused: deny)"| c_gw
```

### Leave to act is taken back while work runs

An agent works under a mandate. The mandate is taken back, the news spreads, and the next call is refused at each provider.

<div class="flow-player" id="p15-flow"
     data-flow-renderer="generic"
     data-flow-scene="examples/scenes/p15-authority-that-ends.scene.jsonl"
     data-flow-label="Leave to act is taken back while work runs">
<p>On the documentation site an animated diagram plays here. The figure below shows the same steps.</p>
</div>

```mermaid
flowchart LR
  accTitle: Leave to act is taken back while work runs
  accDescr: An agent works under a mandate. The mandate is taken back, the news spreads, and the next call is refused at each provider.
  c_i["#gt;_ supervisor"]
  c_cl["agent"]
  c_gw{{"gateway"}}
  c_p1(("pantry 1"))
  c_p2(("pantry 2"))
  c_cl -->|"① at work"| c_gw
  c_gw -->|"① at work"| c_p1
  c_i -->|"② take it back"| c_gw
  c_gw -->|"③ the news spreads"| c_p1
  c_gw -->|"③ the news spreads"| c_p2
  c_p1 -->|"④ wound up"| c_gw
  c_cl --x|"⑤ no more (refused: mandate_revoked)"| c_gw
```

### The same rule at every door

One policy is put on every node. Each node keeps it by itself, so there is no central place to go around.

<div class="flow-player" id="p16-flow"
     data-flow-renderer="generic"
     data-flow-scene="examples/scenes/p16-a-guard-at-every-door.scene.jsonl"
     data-flow-label="The same rule at every door">
<p>On the documentation site an animated diagram plays here. The figure below shows the same steps.</p>
</div>

```mermaid
flowchart LR
  accTitle: The same rule at every door
  accDescr: One policy is put on every node. Each node keeps it by itself, so there is no central place to go around.
  c_pl[("policy")]
  c_a(("agent"))
  c_n1(("kitchen"))
  c_n2(("till"))
  c_au[("record")]
  c_pl -->|"① one policy"| c_a
  c_pl -->|"① one policy"| c_n2
  c_a -->|"② within the rules: call"| c_n1
  c_n1 -->|"② within the rules: answer"| c_a
  c_n1 --x|"③ outside them (refused: Denied)"| c_n2
  c_n2 -->|"④ written down"| c_au
```

## Prove it

### A record that shows when it was changed

Each decision is sealed and linked to the one before it. Whoever changes one later breaks the chain at that place.

<div class="flow-player" id="p17-flow"
     data-flow-renderer="generic"
     data-flow-scene="examples/scenes/p17-a-chain-of-records.scene.jsonl"
     data-flow-label="A record that shows when it was changed">
<p>On the documentation site an animated diagram plays here. The figure below shows the same steps.</p>
</div>

```mermaid
flowchart LR
  accTitle: A record that shows when it was changed
  accDescr: Each decision is sealed and linked to the one before it. Whoever changes one later breaks the chain at that place.
  c_n(("node"))
  c_c[("its chain")]
  c_v["auditor"]
  c_n -->|"① decide"| c_c
  c_n -->|"② link"| c_c
  c_c -->|"③ check"| c_v
  c_c -->|"④ changed later"| c_v
```

### A recorded run, run again

A run writes down everything it was told from outside: the time, chance, and what arrived. Given the same again, it decides the same, or shows where it departs.

<div class="flow-player" id="p18-flow"
     data-flow-renderer="generic"
     data-flow-scene="examples/scenes/p18-run-it-again.scene.jsonl"
     data-flow-label="A recorded run, run again">
<p>On the documentation site an animated diagram plays here. The figure below shows the same steps.</p>
</div>

```mermaid
flowchart LR
  accTitle: A recorded run, run again
  accDescr: A run writes down everything it was told from outside: the time, chance, and what arrived. Given the same again, it decides the same, or shows where it departs.
  c_a(("the run"))
  c_b[("bundle")]
  c_r(("run again"))
  c_a -->|"① record"| c_b
  c_b -->|"② keep"| c_b
  c_b -->|"③ again"| c_r
  c_b -->|"④ a difference"| c_r
```

## Work together

### Work moves through stages, and nobody hands it out

Crates go into a first stage. Free workers take one each, do the work, and put it into the next stage in one move.

<div class="flow-player" id="p19-flow"
     data-flow-renderer="generic"
     data-flow-scene="examples/scenes/p19-a-queue-with-stages.scene.jsonl"
     data-flow-label="Work moves through stages, and nobody hands it out">
<p>On the documentation site an animated diagram plays here. The figure below shows the same steps.</p>
</div>

```mermaid
flowchart LR
  accTitle: Work moves through stages, and nobody hands it out
  accDescr: Crates go into a first stage. Free workers take one each, do the work, and put it into the next stage in one move.
  c_d(("dock"))
  c_q[("queue")]
  c_w1(("sorter 1"))
  c_w2(("sorter 2"))
  c_d -->|"① put"| c_q
  c_q -->|"② take"| c_w1
  c_q -.->|"② take (nothing there)"| c_w2
  c_w1 -->|"③ next stage"| c_q
  c_q -->|"④ done: take out"| c_w2
  c_w2 -->|"④ done: answer"| c_q
```

### Many read a fact, and one uses it

Facts stand on a shared board. Everybody may read them. Using one up is different: exactly one gets it.

<div class="flow-player" id="p20-flow"
     data-flow-renderer="generic"
     data-flow-scene="examples/scenes/p20-a-board-of-facts.scene.jsonl"
     data-flow-label="Many read a fact, and one uses it">
<p>On the documentation site an animated diagram plays here. The figure below shows the same steps.</p>
</div>

```mermaid
flowchart LR
  accTitle: Many read a fact, and one uses it
  accDescr: Facts stand on a shared board. Everybody may read them. Using one up is different: exactly one gets it.
  c_s(("solar roof"))
  c_b[("board")]
  c_f(("forecast"))
  c_c(("battery"))
  c_s -->|"① post"| c_b
  c_b -->|"② read"| c_f
  c_b -->|"② read"| c_c
  c_b -->|"③ claim"| c_c
  c_c -->|"④ used, or given back"| c_b
```

### A job goes to somebody who offered

A job is announced, those who can do it offer, and one offer is accepted by a rule that everybody can check.

<div class="flow-player" id="p21-flow"
     data-flow-renderer="generic"
     data-flow-scene="examples/scenes/p21-offers-for-a-job.scene.jsonl"
     data-flow-label="A job goes to somebody who offered">
<p>On the documentation site an animated diagram plays here. The figure below shows the same steps.</p>
</div>

```mermaid
flowchart LR
  accTitle: A job goes to somebody who offered
  accDescr: A job is announced, those who can do it offer, and one offer is accepted by a rule that everybody can check.
  c_h(("hub"))
  c_j[("the job")]
  c_a(("driver a"))
  c_b(("driver b"))
  c_h -->|"① announce"| c_j
  c_a -->|"② offer"| c_j
  c_b -->|"② offer"| c_j
  c_h -->|"③ award"| c_j
  c_a -->|"④ report"| c_j
  c_h -->|"⑤ sign off"| c_j
```

### A model is asked, within limits

A question is sent to a model that may see it. Limits are checked first, and every step is written to a trace.

<div class="flow-player" id="p22-flow"
     data-flow-renderer="generic"
     data-flow-scene="examples/scenes/p22-a-model-within-limits.scene.jsonl"
     data-flow-label="A model is asked, within limits">
<p>On the documentation site an animated diagram plays here. The figure below shows the same steps.</p>
</div>

```mermaid
flowchart LR
  accTitle: A model is asked, within limits
  accDescr: A question is sent to a model that may see it. Limits are checked first, and every step is written to a trace.
  c_k(("kitchen"))
  c_r(("router"))
  c_m1(("own model"))
  c_m2(("model outside"))
  c_t[("trace")]
  c_k -->|"① ask"| c_r
  c_r --x|"② not that one (refused: deny)"| c_m2
  c_r -->|"③ this one: call"| c_m1
  c_m1 -->|"③ this one: answer"| c_r
  c_r -->|"③ this one: answer"| c_k
  c_r -->|"④ a trace"| c_t
```

### Two organisations work together and stay apart

Each organisation runs its own fleet. One looks up what the other offers, and its call is checked at the other's gateway. The fleets never join.

<div class="flow-player" id="p23-flow"
     data-flow-renderer="generic"
     data-flow-scene="examples/scenes/p23-two-organisations.scene.jsonl"
     data-flow-label="Two organisations work together and stay apart">
<p>On the documentation site an animated diagram plays here. The figure below shows the same steps.</p>
</div>

```mermaid
flowchart LR
  accTitle: Two organisations work together and stay apart
  accDescr: Each organisation runs its own fleet. One looks up what the other offers, and its call is checked at the other's gateway. The fleets never join.
  subgraph c_da["the kitchen's fleet"]
    c_a(("kitchen"))
    c_ga{{"gateway"}}
  end
  subgraph c_db["the foodbank's fleet"]
    c_gb{{"gateway"}}
    c_b(("foodbank"))
  end
  c_x["a friend of the kitchen"]
  c_gb -->|"① say it in public"| c_ga
  c_a -->|"② call across"| c_ga
  c_ga -->|"② call across"| c_gb
  c_gb -->|"③ checked there: call"| c_b
  c_b -->|"③ checked there: answer"| c_gb
  c_gb -->|"③ checked there: answer"| c_ga
  c_ga -->|"③ checked there: answer"| c_a
  c_x --x|"④ stays apart (refused: authentication_required)"| c_gb
```
