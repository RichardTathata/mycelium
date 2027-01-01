# A Strands fleet on Mycelium

[Several agents, one plan, and one who may send a van](../../docs/examples/strands-fleet.md) shows this run as a moving
diagram, walks through its code, and says what it does not show.

| File | What it is |
|---|---|
| [`run_demo.py`](run_demo.py) | starts everything, runs the agents and checks each step |
| [`fleet.py`](fleet.py) | the agents' scripted model, the appointment, and the tool that calls the fleet |
| [`strands_fleet_node.rs`](../strands_fleet_node.rs) | the co-op's authority, and the program of each node |

## What Strands provides, and what Mycelium adds

| Strands Agents | Mycelium |
|---|---|
| The agent loop, tools, the `Swarm` and its handoffs | Where the agents' calls go: skills discovered across the fleet by name, reached through any node's gateway |
| The `SessionManager` interface | The session in the fleet's KV: one node writes it, another resumes from it, and no write goes over what a node has not seen (row O's claims) |
| An A2A client, through `a2a-sdk` | `/a2a` serving the A2A 1.0 methods (row N) behind the action evaluator |
| — | Who may call what: the policy, mandates the gateway establishes from a signed grant and a per-call possession proof, and the evidence journal recording each decision |
