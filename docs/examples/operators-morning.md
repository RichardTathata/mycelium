---
source: examples/operators_morning.rs
members: [examples/observed_fleet.rs]
scene: docs/examples/scenes/operators-morning.scene.jsonl
chapter: 8
themes: [operate, audit]
capabilities: [ST6, OP1, OP2, OP4, OP5, OP7, OP10]
patterns: [P18, P13, P7]
ci: "✓"
---

# Look after a fleet with what it says about itself

## In brief

Somebody in Riverside looks after the nodes of the power co-op for an hour each morning. There is no server that watches
them. Last night the battery did not charge, and nobody knows why. It would be easy to restart everything and hope.

Here the operator asks the nodes instead. Each can say what it protects, what it sees, and why it did something or did
nothing.

In this example you will:

- learn what a configuration protects, before anything starts;
- ask three running nodes how they are;
- find out why one of them did nothing;
- read a setting that the fleet advises for its size;
- restart a node and lose a node, in a copy of the fleet and not in the real one.

<div class="flow-player" id="morning-flow"
     data-flow-renderer="generic"
     data-flow-scene="examples/scenes/operators-morning.scene.jsonl"
     data-flow-label="An operator checks a file, asks three nodes, finds a reason, and tries two faults">
<p>On the documentation site an animated diagram plays here. The figure below shows the same five steps.</p>
</div>

```mermaid
flowchart LR
  accTitle: An operator's morning with three nodes
  accDescr: The operator checks a configuration before anything starts, and asks the running nodes how they are. One node did nothing when it was told to charge, and its own record says why. A node advises a setting. At last a copy of the fleet loses a node and goes on.
  c_o["#gt;_ operator"]
  c_f[("node.toml")]
  c_b(("battery"))
  c_t[("decisions")]
  c_k(("kitchen"))
  c_p(("panels"))
  c_o -->|"① before the start"| c_f
  c_f -->|"① before the start"| c_o
  c_o -->|"② how are you?"| c_b
  c_o -->|"② how are you?"| c_k
  c_o -->|"② how are you?"| c_p
  c_b -->|"② how are you?"| c_o
  c_k -->|"② how are you?"| c_o
  c_p -->|"② how are you?"| c_o
  c_b -->|"③ why nothing?: put in"| c_t
  c_b -->|"③ why nothing?: command"| c_o
  c_b -->|"④ advice"| c_k
  c_b -->|"④ advice"| c_p
  c_p -->|"⑤ what if?"| c_p
```

[How to read the diagrams](reading-the-diagrams.md) explains the shapes and colours.

## Run it

You need a Rust toolchain (the repository pins it in `rust-toolchain.toml`) and permission to open loopback sockets.
From the repository root:

```bash
cargo run --example operators_morning --features tls,metrics
```

**You should see** this. The last part takes longest:

<!-- output: examples::operators_morning -->
```text
[doctor] node.toml: the node would start
[doctor] this program was built with: gateway, tls, consensus, metrics
[doctor]   persist.configured: enforced
[doctor]   mesh.tls: not_configured
[doctor]   audit.chain: not_applicable
[doctor] with the strict profile: refused, and mesh.tls is among the reasons
[battery] ready, sees 2 peers, met no other release
[kitchen] ready, sees 2 peers, met no other release
[panels] ready, sees 2 peers, met no other release
[battery] did not charge: signal.admission said scope_not_admitted
[battery] advises for a fleet of this size: writer_channel_depth = 1024
[what if] restart: 3 of 3 checks held
[what if] partition: 5 of 5 checks held
All assertions passed: every answer came from the nodes themselves.
```

## What this run shows, and what it does not

**What it asserts.** The run stops with an error unless each of these holds. The node's file is accepted and has no key
that the node does not read. With the strict profile it is refused, and the refusal names the missing certificates. Every
node is ready and sees the other two. The battery's own record holds the reason why it did not act. Another node can read
the advice. In the copy of the fleet, every check holds with a restart and with a node that goes silent.

**What is a stand-in.** The three nodes run in one process, each with its own ports. Nothing is charged: the command is a
signal that the battery's own program sends, and the battery was never told that it belongs to the group of batteries.

**What was in force.** The nodes have no certificates and no tokens, and listen on this machine only. The file names a
directory for the state; the three nodes of the run keep nothing on disk, and the copy uses directories of its own.

**What it does not exercise.**

- **Limitation:** a node that takes the advice. No node changes its setting in this run
  ([tuning and scaling](../operate/tuning-and-scaling.md)).
- **Limitation:** a signal from another node. If the battery turns one of those down, its record says nothing about it; it
  holds only refusals of signals that the node sent itself
  ([signals: what is guaranteed](../features/signal-mesh.md#what-it-guarantees-and-what-it-does-not)).
- **Limitation:** sending the record on to a tracing system. The run reads it in the program
  ([span export](../features/span-export.md)).
- **Limitation:** a network that is cut in two, or a fleet on several machines. In the copy, one node goes silent
  ([the faults](../features/test-faults.md#when-to-use-it-and-when-not)).
- **Limitation:** the strict profile in force. The run shows that it refuses, and not a node that meets it
  ([the guarantee report](../features/guarantee-report.md)).
- **Limitation:** bringing the fleet up with Compose or Kubernetes
  ([get and start a node](../operate/get-and-start-a-node.md#on-kubernetes-and-in-the-cloud)).

## Walkthrough

### ① Before anything starts

<a class="flow-step" id="step-1" href="#morning-flow" data-flow-step="1">▶ Show this step</a>

The program `mycelium doctor node.toml` gives this report in a terminal. Here the example asks the library for the same one:

<!-- snippet: examples/operators_morning.rs#doctor -->
```rust title="examples/operators_morning.rs"
let today = doctor::run(Some(Path::new(NODE_FILE)));
assert!(today.refusal.is_none(), "a node with this file starts");
assert!(today.unknown_keys.is_empty(), "and it reads every key in it");
let report = today.report.as_ref().ok_or("the doctor built a node, so it has a report")?;
println!("[doctor] node.toml: the node would start");
println!("[doctor] this program was built with: {}", report.features.join(", "));
for id in ["persist.configured", "mesh.tls", "audit.chain"] {
    println!("[doctor]   {id}: {}", report.entry(id).ok_or("a guarantee of the catalogue")?.resolution.state());
}
```

`enforced` means that a node with this file has the protection in force. `not_configured` means that a setting is missing, and the full report names it.
`not_applicable` means that it does not concern a node like this one. A protection can also be `not_in_build`, if the
program was compiled without it: the line before says what is in this one.

A profile makes a wish into a condition. The same file with the strict one does not start:

<!-- snippet: examples/operators_morning.rs#profile -->
```rust title="examples/operators_morning.rs"
let scratch = std::env::temp_dir().join(format!("operators-morning-{}", std::process::id()));
std::fs::create_dir_all(&scratch)?;
let strict = scratch.join("strict.toml");
std::fs::write(&strict, format!("profile = \"secure-single-domain\"\n{}", std::fs::read_to_string(NODE_FILE)?))?;
let refusal = doctor::run(Some(&strict)).refusal.ok_or("the strict profile must refuse this file")?;
assert_eq!(refusal.stage, "profile");
assert!(refusal.reason.contains("mesh.tls"), "the refusal names what is missing: {}", refusal.reason);
println!("[doctor] with the strict profile: refused, and mesh.tls is among the reasons");
```

### ② How are you?

<a class="flow-step" id="step-2" href="#morning-flow" data-flow-step="2">▶ Show this step</a>

Every node with a gateway answers for itself. `curl` works as well.

<!-- snippet: examples/operators_morning.rs#ask -->
```rust title="examples/operators_morning.rs"
for node in &fleet {
    let base = format!("http://127.0.0.1:{}", node.http);
    let ready = client.get(format!("{base}/ready")).send().await?.status();
    let stats: serde_json::Value = client.get(format!("{base}/stats")).send().await?.json().await?;
    let guarantees: serde_json::Value = client.get(format!("{base}/gateway/guarantees")).send().await?.json().await?;
    assert!(ready.is_success(), "{} is ready", node.name);
    assert_eq!(stats["peers"], 2, "{} sees the other two", node.name);
    assert_eq!(stats["wire_version_refused"], 0, "{} has met no node of another release", node.name);
    assert_eq!(guarantees["started"], true, "the report is the running node's own");
    println!("[{}] ready, sees 2 peers, met no other release", node.name);
}
let metrics = client.get(format!("http://127.0.0.1:{}/metrics", fleet[0].http)).send().await?.text().await?;
assert!(metrics.lines().any(|l| l.starts_with("gossip_peers_connected")), "the numbers for the dashboard are there");
```

### ③ Why did it do nothing?

<a class="flow-step" id="step-3" href="#morning-flow" data-flow-step="3">▶ Show this step</a>

Each node was started with a place for its decisions:

<!-- snippet: examples/operators_morning.rs#node -->
```rust title="examples/operators_morning.rs"
let (port, http) = (if i == 0 { first } else { ports::alloc_port() }, ports::alloc_port());
let mut config = GossipConfig::load_from_file(NODE_FILE)?;
config.bind_port = port;
config.http_port = Some(http);
config.gateway_cors_origins = vec![CONSOLE.into()];
config.persistence = None; // the directory in the file is a server's
if i > 0 {
    config.bootstrap_peers.push(NodeId::new("127.0.0.1", first)?);
}
let agent = Arc::new(GossipAgent::new(NodeId::new("127.0.0.1", port)?, config));
let decisions = Arc::new(DecisionSink::new(SinkConfig::default()));
agent.with_decision_trace(Arc::clone(&decisions));
let trace = SpanCollector::new().with_decision_sink(Arc::clone(&decisions), 1024).map_err(|_| "one collector for each sink")?;
```

Every evening a program on the battery's node tells the group of batteries to charge. Last night nothing happened. The
node's own record has the rule and the reason:

<!-- snippet: examples/operators_morning.rs#why -->
```rust title="examples/operators_morning.rs"
let battery = &mut fleet[0];
// What the battery's own program does every evening.
let _ = battery.agent.mesh().emit("grid/charge", SignalScope::Group("batteries".into()), "charge until noon");
let limit = Instant::now() + Duration::from_secs(20);
let decision = loop {
    if let Some(record) = battery.decisions.snapshot().into_iter().find(|r| r.target.as_deref() == Some("grid/charge")) {
        break record;
    }
    assert!(Instant::now() < limit, "the battery's own record says why it did not charge");
    tokio::time::sleep(Duration::from_millis(50)).await;
};
assert_eq!((decision.rule.as_str(), decision.reason.as_str()), ("signal.admission", "scope_not_admitted"));
assert!(battery.trace.collect()?.spans.contains(&RecordSpan::from_decision(&decision)), "a tracing system would be told the same");
println!("[battery] did not charge: {} said {}", decision.rule, decision.reason);
```

`scope_not_admitted` says that the signal was for a group that this node is not in. It needs `join_group("batteries")`,
and no restart.

### ④ What does the fleet advise?

<a class="flow-step" id="step-4" href="#morning-flow" data-flow-step="4">▶ Show this step</a>

A node can work out from the number of nodes how long its queues should be. It writes that down as advice. Whether
another node takes it is that node's own decision; here even the adviser only looks, because of `reject_all`.

<!-- snippet: examples/operators_morning.rs#advice -->
```rust title="examples/operators_morning.rs"
fleet[0].agent.start_cluster_tuner(Duration::from_secs(1), mycelium::reject_all());
let advice = "sys/config/writer_channel_depth";
until("the kitchen has read the advice", || fleet[1].agent.kv().get(advice).is_some()).await;
let depth = fleet[1].agent.kv().get(advice).and_then(|b| b[..].try_into().ok()).map(u64::from_le_bytes).ok_or("a number")?;
println!("[battery] advises for a fleet of this size: writer_channel_depth = {depth}");
```

### ⑤ What if?

<a class="flow-step" id="step-5" href="#morning-flow" data-flow-step="5">▶ Show this step</a>

`mycelium test --faults` builds a fleet of its own from the same files, and breaks that one:

<!-- snippet: examples/operators_morning.rs#faults -->
```rust title="examples/operators_morning.rs"
let mut options = faults::Options::default();
options.config = Some(NODE_FILE.into());
options.classes = vec![Class::Restart, Class::Partition];
// A fleet of its own, built from the same files. It brings its own runtime, so it gets its own thread.
let tried = std::thread::spawn(move || faults::run(&units, &[], &CheckOptions::default(), &options))
    .join()
    .map_err(|_| "the fault run panicked")?
    .map_err(|e| format!("the files were refused: {e:?}"))?;
for class in &tried.classes {
    let held = class.checks.iter().filter(|c| c.ok == Some(true)).count();
    println!("[what if] {}: {held} of {} checks held", class.class.name(), class.checks.len());
    assert!(matches!(class.state, ClassState::Passed), "{class:#?}");
}
assert_eq!(tried.exit_code(), 0);
```

## What to try next

- Let the battery join the group: `fleet[0].agent.mesh().join_group("batteries")` before the signal. The run stops where
  it looks for the reason, since there is none any more.
- Misspell a key in `examples/operators_morning/node.toml`. The run stops where it checks for keys that nobody reads.
- Look at the same fleet in a browser. Add `-- --stay` to the command: the run then prints the address of the
  [Ops Console](../../examples/ops_console/README.md), a page that asks each node by itself. The program
  `observed_fleet` starts a fleet for it that also has some work in a queue.

## Where this matters

- [Operations](../operate/README.md): [before you go live](../operate/before-go-live.md),
  [watching the fleet](../operate/watching-the-fleet.md), and [diagnosing](../operate/diagnosing.md).
- [Audit](../audit/README.md): show [what a node enforces](../audit/what-a-node-enforces.md), in the node's own words.
- Go deeper: [doctor](../features/doctor.md), and [fault classes](../features/test-faults.md).
- Next: [ask any node what is wrong](diagnostics.md).

## Tested by

- The CI job **Test (core, binaries, integration, examples)** runs this example on every change (✓), and fails when an assertion does.
- The Ops Console is opened in a real browser in CI against `observed_fleet`, and not against this program.
- The diagram's names are checked against the code (`scripts/check-scene-names.py`), and the code on this page is a
  copy that is compared with the example (`scripts/sync-snippets.py`).
