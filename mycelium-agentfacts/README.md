# mycelium-agentfacts

A node says in public what it is and what it can do, and signs it. Anybody can fetch that and check it, also somebody who belongs to another organisation and has no token.
[AgentFacts](../docs/features/agentfacts.md) says what is in it, what it gives away, and what it does not prove.

```rust,ignore
let mut opts = FactsOptions::default();
opts.endpoints = vec![..];                 // where you can be reached
opts.locality = Some("eu-west".into());
mycelium_agentfacts::mount_agent_facts(&agent, opts);   // before the start
agent.start().await?;
```

Nothing is published until you call this. Then two addresses answer without a token:

| Address | Shows |
|---|---|
| `/.well-known/agent-facts.json` | this node: its capabilities, its public key, where it is |
| `/.well-known/agent-facts/domain.json` | what all nodes of the fleet have published about themselves, each line signed by its node |

`try_publish_field(agent, field, value)` adds a line to the second. Do it again within `ttl_secs`, five minutes unless you say otherwise, or the line goes. `read_verified_fields` reads the lines of a node, and leaves out what is forged or too old.

The node needs a `[tls]` identity to sign with. [How to check a document in any language](../docs/reference/signatures.md#checking-agentfacts-from-outside-the-fleet) is described step by step.

The names of the fields are ours. One function, `to_nanda_jsonld`, turns them into the form that the NANDA project proposes. That form still changes, and then only this function does.

## What this does not establish

- **That it is true.** The signature shows who said it.
- **That you may use it.** To let another organisation call you, use [federation](../docs/features/federation.md).
- **That it still holds.** A cache may keep the page for `ttl_secs`. Each line has the time at which it was made.
