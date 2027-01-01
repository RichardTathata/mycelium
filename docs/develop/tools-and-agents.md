---
theme: develop
---

# Give agents tools, and let agents call each other

```mermaid
flowchart LR
  accTitle: Three kinds of things an agent can reach, and two doors from outside
  accDescr: Inside the fleet an agent finds tools, prompt skills and other agents by looking in the shared state. Programs outside reach the same things through the gateway, tools over MCP and agents over A2A. Both doors can ask a policy before a call runs.
  subgraph F["the fleet"]
    AG(("agent")) --> T["tools<br/>a function"]
    AG --> P["prompt skills<br/>a model and a text"]
    AG --> S["skill nodes<br/>another agent"]
  end
  MCPC["an MCP client"] -->|"/mcp"| G{{"gateway"}}
  A2AC["an A2A agent"] -->|"/a2a"| G
  G --> T
  G --> S
```

## What it is

An agent is a program that lets a model decide what to do next. It needs things to call. In a fleet there are three kinds: a
**tool** is a function; a **prompt skill** is a model with a fixed text around the question; a **skill** is another agent with a
node of its own. All three are announced in the shared state, so an agent looks up what is there at the moment it needs it.

Programs outside the fleet use two open standards: [MCP](../guide/00-concepts.md#mcp-tool) for tools and
[A2A](../guide/00-concepts.md#a2a-agent-card) for agents.

## Why it matters

The assistant of the Riverside co-op could answer questions about weather and prices. On Monday somebody started a node that knows
the bus times. Nobody changed the assistant. On its next question it found the new tool and used it. On Friday the node was
switched off, and the assistant stopped offering bus times.

## When to use it, and when not

| You have | Make it |
|---|---|
| a function: look something up, compute, call an API | a tool |
| one question to a model, with the same text around it each time | a prompt skill |
| a role that plans and calls others | a skill, as a node of its own |
| one fixed function that only your own program uses | nothing of this. Call it |

## How

### Offer a tool

It needs a name, a description with a JSON schema, and the function:

<!-- snippet: examples/coop/src/bin/mcp_toolgrowth.rs#register-tool -->
```rust title="examples/coop/src/bin/mcp_toolgrowth.rs"
let _ping = host.agent.mcp().register_mcp_tool(
    "ping",
    json!({"name": "ping", "description": "liveness echo (compiled-in)"}),
    |_args| async move { Ok(json!({"pong": true})) },
);
```

Keep the handle. When it is dropped, the tool is gone. The model chooses by your description, so write when to use the tool, not
how it works. Any node finds the tools of the fleet under the prefix `tools/` in its own copy, and calls one with the kind
`mcp.invoke`.

A Python or TypeScript program offers a tool through its node with `serve_tool` or `serveTool`. Such a tool can be called only
through the gateway of that node ([the rules](../features/mcp-tools.md#providing-a-tool-from-an-sdk-application)).

### Bring in the tools of another server

If you already have an MCP server, name it in the configuration, and its tools appear among the others:
[`[[mcp_bridge]]`](../reference/configuration.md#mcp_bridge), or `connect_mcp_server(url)` in code. If the server stops
answering, its tools disappear until it answers again. A name that this node already uses is not given away
([bridges](../features/mcp-tools.md)).

### Offer a model

A node that can reach a model offers it as a prompt skill. This needs a build with `llm`. The example uses a stand-in for the
model, which returns what it gets:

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

Any node then calls `call_prompt_skill("routing", "suggest", …)`, and over HTTP it is `POST /gateway/llm/call`. The text lives in
the shared state. Change it with `update_prompt`, and the next call uses the new one, with no restart. `mycelium declare` does the
same from files in your project ([declare](../features/declare.md)).

### Several nodes with the same model

A plain call takes one of the nodes that offer the model and does not ask how busy it is. If you want the free one, and another one
when the first does not answer, use the router from `mycelium-reason`:

<!-- snippet: mycelium-reason/examples/fleet_reasoning.rs#router -->
```rust title="mycelium-reason/examples/fleet_reasoning.rs"
let router = InferenceRouter::new(
    Arc::clone(&coord),
    { let mut router_cfg = RouterConfig::default(); router_cfg.call_timeout = Duration::from_secs(3); router_cfg },
);
```

`router.call(&query, question, …)`, with `ModelQuery::new("fable-mini")` as the query, leaves out nodes that are gone or overloaded, prefers the least busy, and goes to the next one
on a failure. A node that did not answer in time may still have done the work, so a question can be answered, and paid for, twice. The
router waits eight seconds before it moves on (`failover_timeout`); `call_timeout` is for the last try. Programs that speak the OpenAI protocol use the same router by changing their base address to
`http://<node>/gateway/reason/v1` ([the router](../features/reason-router.md)). The `mycelium` program does not contain it; a node
of your own mounts it.

### Make an agent a node

`skillrunner` reads a file that describes one agent: its name, its text, its model, and the other skills it may call. It starts a
node for it. You build it from source, with `cargo build --bin skillrunner`
([skills](../features/skills.md), [the manual](../reference/skillrunner.html)).

If several nodes offer the same skill, an agent takes the first one it finds. It does not spread the work. For that, use
[a queue](README.md#which-way-to-share-work).

### Open the doors to the outside

| Door | For | Turn it on |
|---|---|---|
| `/mcp` | clients that use MCP tools | there when the node has a gateway |
| `/a2a` | agents that speak A2A | [`gateway_a2a = true`](../reference/configuration.md#gateway_a2a), in a build with `a2a`, as the ready-made program is |

An A2A client needs nothing from us. It reads the card of the node, which lists the skills, and sends a message. This is the plain
`a2a-sdk` for Python:

<!-- snippet: tests/a2a-sdk/test_a2a_sdk.py#message -->
```python title="tests/a2a-sdk/test_a2a_sdk.py"
def _message(text, skill=None):
    from a2a.helpers.proto_helpers import new_text_message
    from a2a.types import Role, SendMessageRequest

    msg = new_text_message(text, role=Role.ROLE_USER)
    if skill is not None:
        msg.metadata.update({"skillId": skill})
    return SendMessageRequest(message=msg)
```

A client that names no skill reaches the one in
[`gateway_a2a_default_skill`](../reference/configuration.md#gateway_a2a_default_skill). Prompt skills are not on the card.

**`/a2a` is open to everybody who reaches it.** A token does not close it. What closes it is a policy that decides each call, and
the same policy decides which tools may run over `/mcp`: [authorising actions](../guide/20-authorising-actions.md).

## Limitations

- **Limitation:** rules that you attach at a gateway hold only for calls that come in through that gateway. A call from another node
  goes past them, unless the provider checks for itself ([provider enforcement](../features/provider-enforcement.md)).
- **Limitation:** a description is a claim. Nothing checks that a tool does what it says
  ([MCP tools](../features/mcp-tools.md#what-it-guarantees-and-what-it-does-not)).
- **Limitation:** without a policy, every tool is open to everybody who may use `/mcp`
  ([action authorisation](../features/action-authorisation.md)).
- **Limitation:** a bridged server cannot be made to stop a call that runs
  ([MCP tools](../features/mcp-tools.md#what-it-guarantees-and-what-it-does-not)).
- **Limitation:** the answer of a model comes back in one piece, also where the protocol offers a stream
  ([the router](../features/reason-router.md#the-openai-compatible-door)).
- **Limitation:** nothing here judges whether an answer is good
  ([the router](../features/reason-router.md#when-to-use-it-and-when-not)).

## Examples that show this

- [`mcp_toolgrowth`](../../examples/README.md#the-capability-matrix): an agent needs a tool that no node has; a host installs it,
  and the agent calls it.
- [`fleet_reasoning`](../../mycelium-reason/examples/README.md#fleet_reasoning): two nodes offer one model, one of them is stopped,
  and the next call goes to the other.
- [`three_node_demo`](../../examples/chat/README.md): a chat in the browser whose model finds new tools while it runs. It needs
  Ollama.
- [`community`](../../examples/community/README.md): three agents write an article together. It needs a model.
- [`a2a_langchain`](../../examples/a2a_langchain/README.md): a LangChain and an AutoGen agent use the skills of a fleet.

## Reference

- [MCP tools](../features/mcp-tools.md), [A2A](../features/a2a.md), [prompt skills](../features/llm-prompt-skills.md),
  [skills](../features/skills.md), [the reason router](../features/reason-router.md).
- [Frameworks and SDKs](sdks-and-frameworks.md).
