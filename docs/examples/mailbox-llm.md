---
source: examples/coop/src/bin/mailbox_llm.rs
scene: docs/examples/scenes/mailbox-llm.scene.jsonl
chapter: 3
themes: [develop]
capabilities: [SG5, GC23]
patterns: [P10, P22]
ci: "✓"
---

# Hand a question to one node, and get the answer back

## In brief

A donation arrives at a depot of the Food-Rescue Co-op of Riverside, and somebody has to decide which kitchen gets it.
The depot that takes in the food does not decide this. It puts a question into the mailbox of another depot, and goes
on with its work. That depot takes the questions out one after the other, asks a language model for advice, and puts
each answer into the mailbox of the one who asked.

A plain message is gone when nobody listens at that moment. What lies in a mailbox waits until the node it is for hands
it to a program there.

In this example you will:

- offer a prompt and a model as a skill, which other nodes can call by name;
- put three questions into another node's mailbox;
- take them out in order, and call the skill for each;
- get three answers back, in order.

<div class="flow-player" id="mailbox-flow"
     data-flow-renderer="generic"
     data-flow-scene="examples/scenes/mailbox-llm.scene.jsonl"
     data-flow-label="A question and its answer travel through two mailboxes">
<p>On the documentation site an animated diagram plays here. The figure below shows the same five steps.</p>
</div>

```mermaid
flowchart LR
  accTitle: A question goes into a mailbox, and the answer comes back to another
  accDescr: depot-intake puts a question into the mailbox of depot-triage. depot-triage takes it out, asks the skill on kitchen-router where the food should go, and puts the answer into the mailbox of depot-intake.
  c_i(("depot-intake"))
  c_mt[("triage's mailbox")]
  c_mi[("intake's mailbox")]
  c_t(("depot-triage"))
  c_r(("kitchen-router"))
  c_r -->|"① a skill"| c_t
  c_i -->|"② ask"| c_mt
  c_mt -->|"③ take one out"| c_t
  c_t -->|"④ consult: call"| c_r
  c_r -->|"④ consult: answer"| c_t
  c_t -->|"⑤ answer: put in"| c_mi
  c_mi -->|"⑤ answer: take out"| c_i
```

[How to read the diagrams](reading-the-diagrams.md) explains the shapes and colours.

## Run it

You need a Rust toolchain (the repository pins it in `rust-toolchain.toml`) and permission to open loopback sockets. You
need no model and no key. From the repository root:

```bash
cargo run -p mycelium-coop-examples --bin mailbox_llm
```

**You should see** the three depots start, three questions and three answers:

<!-- output: examples/coop/ci_smoke.sh::mailbox_llm -->
```text
[kitchen-router] registered skill routing/suggest (EchoBackend)
…
[depot-intake] → asked triage to route donation #1 — 12 crates mixed veg from borough-market (origin: southwark)  (queued=true)
[depot-intake] → asked triage to route donation #2 — 8 trays of eggs from borough-market (origin: southwark)  (queued=true)
[depot-intake] → asked triage to route donation #3 — 30 loaves of bread from borough-market (origin: southwark)  (queued=true)
…
[depot-intake] ← triage replied: [1] echo: Route this donation to the nearest community kitchen: donation #1 — 12 crates mixed veg from borough-market (origin: southwark)
[depot-intake] ← triage replied: [2] echo: Route this donation to the nearest community kitchen: donation #2 — 8 trays of eggs from borough-market (origin: southwark)
[depot-intake] ← triage replied: [3] echo: Route this donation to the nearest community kitchen: donation #3 — 30 loaves of bread from borough-market (origin: southwark)
All assertions passed — 3 donations routed via the mailbox, in order.
```

Each answer repeats its question, because the model is a stand-in.

## What this run shows, and what it does not

**What it asserts.** The run stops with an error unless each of these holds. Each of the three questions gets an
answer. Each answer names the food of its own question, so it went through the skill and belongs there. The answers come out in the order of
their time stamps.

**What is a stand-in.** The model is an echo: it gives back the text it was sent, after `echo:`. No kitchen is chosen.
The three depots run in one process, each with its own port.

**What was in force.** The nodes talk over TLS, with certificates made for this run. The co-op's programs are built with
the library's `tls` feature, which is not in its default build. The question to a model needs the `llm` feature as well.
Nothing is written to disk. Before the first question, the program waits until the nodes know each other, and makes one
call to the skill that it throws away.

**What it does not exercise.**

- **Limitation:** a program that stops with questions in hand. The mailbox hands questions over ahead of the work, here up
  to 64 of them, and deletes each one as it does. Those that the program has not worked on yet are lost with it
  ([the mailbox: what it guarantees, and what it does not](../features/mailbox.md#what-it-guarantees-and-what-it-does-not)).
- **Limitation:** an answer that comes twice. After a restart an event can be handed over again
  ([the same page](../features/mailbox.md#what-it-guarantees-and-what-it-does-not)).
- **Limitation:** who really asked. The name of the sender is written by the sender and nobody checks it, so do not
  decide on it what somebody may do
  ([the same page](../features/mailbox.md#what-it-guarantees-and-what-it-does-not)).
- **Limitation:** whether the advice is any good. That depends on the model you use
  ([prompt skills](../features/llm-prompt-skills.md#what-it-guarantees-and-what-it-does-not)).

## Walkthrough

### ① One node offers a skill

<a class="flow-step" id="step-1" href="#mailbox-flow" data-flow-step="1">▶ Show this step</a>

A prompt skill is a prompt with a gap for the input, and a model that answers it. `kitchen-router` registers one under
the name `routing/suggest`. From then on other nodes find it by that name.

<!-- snippet: examples/coop/src/bin/mailbox_llm.rs#skill -->
```rust title="examples/coop/src/bin/mailbox_llm.rs"
let template = PromptTemplate {
    system: "You are the co-op's food-routing assistant.".into(),
    user_template: "Route this donation to the nearest community kitchen: {{input}}".into(),
    max_tokens: 128,
    temperature: 0.0,
    metadata: HashMap::new(),
};
let backend: Arc<dyn LlmBackend> = Arc::new(EchoBackend);
let _skill = router.agent.llm()
    .register_prompt_skill("routing", "suggest", template, backend)
    .await?;
```

### ② The intake depot asks

<a class="flow-step" id="step-2" href="#mailbox-flow" data-flow-step="2">▶ Show this step</a>

`depot-intake` writes one event for each donation. An event needs the id of the node it is for and a kind, here
`triage.ask`. The call returns at once. `queued` says that the event is on its way, and not that somebody has read it.

<!-- snippet: examples/coop/src/bin/mailbox_llm.rs#ask -->
```rust title="examples/coop/src/bin/mailbox_llm.rs"
for (id, items) in (1..).zip(ITEMS) {
    let donation = Donation::new(id, "borough-market", items, "southwark");
    let queued = intake.agent.service().deliver_event(&triage_id, "triage.ask", donation.to_bytes());
    println!("[{}] → asked triage to route {}  (queued={queued})", intake.name, donation.summary());
}
```

### ③ The triage depot takes a question out

<a class="flow-step" id="step-3" href="#mailbox-flow" data-flow-step="3">▶ Show this step</a>

`depot-triage` opens its mailbox for that kind and works in a loop. Everything that waited comes out in the order of the
time stamps.

<!-- snippet: examples/coop/src/bin/mailbox_llm.rs#actor -->
```rust title="examples/coop/src/bin/mailbox_llm.rs"
let (_ask_mbox, mut ask_rx) = triage.agent.service().open_mailbox("triage.ask", 64);
let triage_agent = Arc::clone(&triage.agent);
let processor = tokio::spawn(async move {
    while let Some(ev) = ask_rx.recv().await {
        let Some(donation) = Donation::from_bytes(&ev.payload) else { continue };
        let advice = triage_agent.llm()
            .call_prompt_skill("routing", "suggest", &donation.summary(), HashMap::new(), Duration::from_secs(5))
            .await;
        let reply = match advice {
            Ok(out) => format!("[{}] {}", donation.id, out),
            Err(e)  => format!("[{}] triage error: {e}", donation.id),
        };
        triage_agent.service().deliver_event(&ev.sender, "triage.reply", reply.into_bytes());
    }
});
```

1. `open_mailbox` gives a handle and a receiver. The mailbox stays open as long as the handle lives.
2. `ev.sender` is where the answer goes.

### ④ It asks the skill

<a class="flow-step" id="step-4" href="#mailbox-flow" data-flow-step="4">▶ Show this step</a>

In the same loop, `call_prompt_skill` finds a node that offers `routing/suggest`, sends it the text and waits up to five
seconds. If the call fails, the answer says so. Only an event that is no donation at all is left without one.

### ⑤ The answer comes back

<a class="flow-step" id="step-5" href="#mailbox-flow" data-flow-step="5">▶ Show this step</a>

The answer is an event too, of the kind `triage.reply`. `depot-intake` opened a mailbox for it before it asked.

<!-- snippet: examples/coop/src/bin/mailbox_llm.rs#replies -->
```rust title="examples/coop/src/bin/mailbox_llm.rs"
for _ in ITEMS {
    match tokio::time::timeout(Duration::from_secs(10), reply_rx.recv()).await {
        Ok(Some(ev)) => {
            let text = String::from_utf8_lossy(&ev.payload).to_string();
            println!("[{}] ← triage replied: {text}", intake.name);
            replies.push((ev.hlc_ts, text));
        }
```

At the end the program looks for one answer to each question, about the food that was asked about:

<!-- snippet: examples/coop/src/bin/mailbox_llm.rs#belongs -->
```rust title="examples/coop/src/bin/mailbox_llm.rs"
for (id, items) in (1..).zip(ITEMS) {
    let about = replies.iter().filter(|(_, t)| t.starts_with(&format!("[{id}] ")) && t.contains(items)).count();
    assert_eq!(about, 1, "one reply to donation {id}, and it is about {items}");
}
```

Then it sorts the answers by time stamp and checks that this changes nothing:

<!-- snippet: examples/coop/src/bin/mailbox_llm.rs#in-order -->
```rust title="examples/coop/src/bin/mailbox_llm.rs"
let mut ordered = replies.clone();
ordered.sort_by_key(|(ts, _)| *ts);
assert_eq!(ordered, replies, "replies were delivered in causal (HLC) order");
```

## What to try next

- Change the text in `user_template`. Every answer changes with it, because the echo gives back the filled-in prompt.
- Register a model of your own in place of the echo
  ([how a model becomes a skill](../features/model-serving.md)). The run checks that each answer repeats the food it was
  asked about. A model that says it in other words does not pass, and you have to change that check.

## Where this matters

- [Developer](../develop/README.md): hand work to one node that may be busy, and get an answer later.
- Go deeper: [the mailbox](../features/mailbox.md) and [prompt skills](../features/llm-prompt-skills.md).
- Before: [pass over a depot that is full](stigmergy.md), where nobody is asked at all.

## Tested by

- The CI job **Food-Rescue Co-op example suite** runs this example on every change (✓), and fails when an assertion
  does.
- The diagram's names are checked against the code (`scripts/check-scene-names.py`), and the code on this page is a
  copy that is compared with the example (`scripts/sync-snippets.py`).
