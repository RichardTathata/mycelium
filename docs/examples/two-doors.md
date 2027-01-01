---
source: examples/two_doors.rs
scene: docs/examples/scenes/two-doors.scene.jsonl
chapter: 6
spine: 7
themes: [secure, develop, operate, audit]
capabilities: [GC21, GA1, SE9, EX14]
patterns: [P14]
ci: "✓"
---

# One kitchen, two doors, one rule

## In brief

The Community Kitchen in Riverside cooks to order. Its own agents order over MCP and show a token. Agents of other
organisations order over A2A, where anybody may knock without one. The rule is the same: dana may order up to forty
portions, and nobody else may. If the rule stood at the first door only, an agent could pass it by using the second. Here
one rule is asked at both, before an order reaches the kitchen.

In this example you will:

- put one rule in front of a tool and a skill;
- see an order permitted, denied, and refused because the rule could not decide;
- order without a token, at each door;
- see that the kitchen is told who asked.

<div class="flow-player" id="doors-flow"
     data-flow-renderer="generic"
     data-flow-scene="examples/scenes/two-doors.scene.jsonl"
     data-flow-label="One rule at the MCP door and the A2A door">
<p>On the documentation site, an animated diagram plays here. The diagram below shows the same steps.</p>
</div>

```mermaid
flowchart LR
  accTitle: One kitchen, two doors
  accDescr: A kitchen takes orders over MCP and over A2A. One rule is asked at both doors. What it permits is cooked, and what it denies or cannot decide never reaches the kitchen.
  c_dana["dana"]
  c_anon["no token"]
  c_mcp{{"MCP door"}}
  c_a2a{{"A2A door"}}
  c_cook(("kitchen"))
  c_dana -->|"① permitted: call"| c_mcp
  c_mcp -->|"① permitted: call"| c_cook
  c_cook -->|"① permitted: answer"| c_mcp
  c_dana -->|"② denied"| c_mcp
  c_mcp --x|"② denied (refused: deny)"| c_cook
  c_dana -->|"③ not decided"| c_mcp
  c_mcp --x|"③ not decided (refused: indeterminate)"| c_cook
  c_anon -->|"④ the other door"| c_a2a
  c_a2a --x|"④ the other door (refused: deny)"| c_cook
  c_dana -->|"⑤ told who asked: call"| c_a2a
  c_a2a -->|"⑤ told who asked: call"| c_cook
  c_cook -->|"⑤ told who asked: answer"| c_a2a
```

## Run it

You need the repository and a Rust toolchain. From the repository root:

```bash
cargo run --example two_doors --features tls,a2a,compliance
```

**You should see**:

<!-- output: examples::two_doors -->
```text
MCP  nobody {"portions":30} -> HTTP 401, before the rule is asked
MCP  dana {"portions":30} -> ordered
MCP  dana {"portions":300} -> refused: …
MCP  dana {"for":"the harvest supper"} -> refused: …
MCP  eli {"portions":30} -> refused: …
A2A  nobody "30 portions" -> refused: …
A2A  dana "300 portions" -> refused: …
A2A  dana "30 portions" -> ordered
cooked: 2 of the 8 orders, one from each door, and the cook was told that token:kitchen/dana asked

two_doors: PASS
```

## What this run shows, and what it does not

**What it asserts.** The program stops with an error unless each of the eight orders is answered as above, with a denial
(`-32030`) told from an order that could not be decided (`-32031`), exactly two of them are cooked, and the cook behind the A2A door is told that `token:kitchen/dana` asked.

**What is a stand-in.** The kitchen is a counter. The gateway, the rule and the kitchen run on one node, so no order crosses
a network. The rule is a few lines of Rust; a policy file would stand behind the same interface.

**What was in force.** Two named tokens with the scope `mcp:invoke`, a node certificate from a CA that the program makes for
itself, and the rule. The build needs the features `tls`, `a2a` and `compliance`: without `a2a` the second door does not
exist. Only a `compliance` build checks the scopes of a token, and a node built without it does not start with a table of
tokens.

**What it does not exercise.**

- **Limitation:** a member that calls the kitchen directly passes neither door. The kitchen must then check for itself
  ([provider enforcement](../features/provider-enforcement.md)).
- **Limitation:** the record of each decision. This node has no journal attached, and the program reads none
  ([the evidence journal](../features/evidence-journal.md)).
- **Limitation:** a stolen token. Whoever holds dana's token is dana here ([who may do what](../operations/rbac.md)).

## Walkthrough

### ① One rule, and an order it permits

<a class="flow-step" id="step-1" href="#doors-flow" data-flow-step="1">▶ Show this step</a>

<!-- snippet: examples/two_doors.rs#rule -->
```rust title="examples/two_doors.rs"
/// Who may order, and how much. It is asked before an order is passed on, whichever door the order came to.
struct Orders;

impl ActionEvaluator for Orders {
    /// The arguments this rule reads. It is shown these, and a digest of them all.
    fn security_relevant_arguments(&self) -> Vec<String> {
        vec!["portions".into(), "text".into()]
    }

    fn mapping(&self, operation: &str, resource: &str) -> ActionMapping {
        let what = resource.split('@').next().unwrap_or("");
        match (operation, what) {
            ("tools/call", "tool:kitchen.order") | ("skill.invoke", "skill:kitchen/order") => ActionMapping::mapped("orders", REVISION),
            _ => ActionMapping::unmapped("orders", REVISION),
        }
    }

    fn evaluate(&self, call: &ActionEnvelope) -> Decision {
        let arg = |name: &str| call.selected_arguments.get(name);
        // Over MCP the order is {"portions": 30}, over A2A the text "30 portions".
        let in_words = || arg("text")?.as_str()?.split_whitespace().next()?.parse().ok();
        let portions: Option<u64> = arg("portions").and_then(Value::as_u64).or_else(in_words);
        let who = call.actor.to_string();
        match portions {
            _ if who != DANA => Decision::deny(format!("{who} may not order"), REVISION),
            Some(n) if n <= 40 => Decision::permit(format!("{n} portions, forty at most"), REVISION),
            Some(n) => Decision::deny(format!("{n} portions are more than forty"), REVISION),
            None => Decision::indeterminate("the order does not say how many portions", REVISION),
        }
    }
}
```

1. `security_relevant_arguments` names the values that the rule reads. It is shown these and a digest of them all.
2. `mapping` says which calls the rule speaks about: the tool at one door, the skill at the other.
3. `evaluate` answers for one call. `call.actor` is who asks.

One evaluator is attached to the node, and both doors ask it:

<!-- snippet: examples/two_doors.rs#doors -->
```rust title="examples/two_doors.rs"
let mut config = GossipConfig::default();
config.bind_port = gossip;
config.http_port = Some(http);
config.gateway_identity_issuer = Some("kitchen".into());
config.gateway_named_tokens = ["dana", "eli"]
    .map(|name| GatewayNamedToken::new(name, format!("{name}-token"), vec!["mcp:invoke".to_string()]))
    .into();
let mut tls = TlsConfig::default();
tls.auto_cert_dir = certs.clone();
config.tls = Some(tls);
let kitchen = Arc::new(GossipAgent::new(NodeId::new("127.0.0.1", gossip).unwrap(), config).with_a2a());
kitchen.with_action_evaluator(Arc::new(Orders));
kitchen.start().await.expect("the kitchen opens");
```

### ② Too many portions

<a class="flow-step" id="step-2" href="#doors-flow" data-flow-step="2">▶ Show this step</a>

Three hundred portions are denied. The token lets dana use tools; it says nothing about how many portions. That is what the
rule is for, and it can judge the number because it asked for it by name.

### ③ The rule cannot decide

<a class="flow-step" id="step-3" href="#doors-flow" data-flow-step="3">▶ Show this step</a>

An order that does not say how many portions is neither permitted nor denied. `Decision::indeterminate` says that, and the
gateway refuses. A missing value does not count as a yes.

### ④ The door without a token

<a class="flow-step" id="step-4" href="#doors-flow" data-flow-step="4">▶ Show this step</a>

At `/mcp` a call without a token ends with HTTP 401, and the rule is not asked. At `/a2a` it is let in as `anonymous`, so the
rule is the only check there. A token that the gateway does not know ends with 401 at both doors.

<!-- snippet: examples/two_doors.rs#call -->
```rust title="examples/two_doors.rs"
let over_mcp = |args: Value| json!({"jsonrpc": "2.0", "id": 1, "method": "tools/call", "params": {"name": "kitchen.order", "arguments": args}});
// Over A2A an order is a task with an id. A task belongs to whoever sent it first, so each order has an id of its own.
let over_a2a = |task: &str, text: &str| json!({"jsonrpc": "2.0", "id": 1, "method": "tasks/send", "params": {
    "id": task, "skillId": "kitchen/order", "message": {"role": "user", "parts": [{"type": "text", "text": text}]}}});
let post = |path: &str, token: Option<&str>, body: Value| {
    let call = client.post(format!("{base}{path}")).json(&body);
    let call = match token {
        Some(name) => call.bearer_auth(format!("{name}-token")),
        None => call,
    };
    async move { call.send().await.expect("the kitchen answers") }
};
```

### ⑤ The kitchen is told who asked

<a class="flow-step" id="step-5" href="#doors-flow" data-flow-step="5">▶ Show this step</a>

<!-- snippet: examples/two_doors.rs#serve -->
```rust title="examples/two_doors.rs"
let cooked = Arc::new(AtomicU64::new(0));
// The tool, for the kitchen's own agents.
let pots = Arc::clone(&cooked);
let _tool = kitchen.mcp().register_mcp_tool(
    "kitchen.order",
    json!({"type": "object", "properties": {"portions": {"type": "integer"}}}),
    move |_order| {
        pots.fetch_add(1, Ordering::SeqCst);
        async move { Ok(json!({"ordered": true})) }
    },
);
// The skill, for the agents of others. The cook is told who asked, not only which gateway passed it on.
let _skill = kitchen.capabilities().advertise_capability(Capability::new("kitchen", "order"), Duration::from_secs(60));
let mut orders = kitchen.service().rpc_rx("skill.invoke");
let (cook, pots) = (Arc::clone(&kitchen), Arc::clone(&cooked));
tokio::spawn(async move {
    while let Some(order) = orders.recv().await {
        let caller = cook.gateway_caller(&order).ok().flatten().map_or("nobody known".into(), |c| c.principal);
        pots.fetch_add(1, Ordering::SeqCst);
        cook.service().rpc_respond(&order, format!("ordered for {caller}").into_bytes());
    }
});
```

1. The tool's handler gets the order only.
2. `gateway_caller` gives the cook the caller that the gateway vouches for, with the gateway's signature checked.

## What to try next

- Let eli order at one door only, by asking for `call.operation` in the rule.
- Leave out `with_action_evaluator`. The program stops at dana's three hundred portions, which are now cooked. Take the part
  over MCP out as well, and order without a token over A2A.
- Next in the journey: what happens when a right ends while work is running, in
  [authorising actions](../guide/20-authorising-actions.md).

## Where this matters

Use this where agents of your own and of others reach the same tools. If only your own agents call, and every tool is open
to all of them, the scopes of a token are enough ([who may do what](../operations/rbac.md)). For security,
[before you go live](../operate/before-go-live.md) has the checks for the door without a token, and
[the Security pages](../secure/README.md) the rest. For developers, [tools and agents](../develop/tools-and-agents.md) and
[the Developer pages](../develop/README.md). For operators, [the Operations pages](../operate/README.md). For
auditors, [the Audit pages](../audit/README.md): each of these decisions [is kept](../audit/decisions-and-evidence.md).

## Tested by

CI runs this program on every change, in the job `Test`, and compares what it prints with this page. Streams at the A2A door
are tested in `src/agent/http/ae_seam_tests.rs`.
