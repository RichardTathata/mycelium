# A Strands fleet on Mycelium

[Several agents, one plan, and one who may send a van](../../docs/examples/strands-fleet.md) shows this run as a moving
diagram, walks through its code, and says what it does not show. Start there.

| File | What it is |
|---|---|
| [`run_demo.py`](run_demo.py) | starts everything, runs the agents and checks each step |
| [`fleet.py`](fleet.py) | the agents' scripted model, the appointment, and the tool that calls the fleet |
| [`strands_fleet_node.rs`](../strands_fleet_node.rs) | the co-op's authority, and the program of each node |

| Strands has | Mycelium adds |
|---|---|
| the agents, their tools, and who hands over to whom | skills that are found by name, at any node of the fleet |
| sessions | a session that another node can go on with, and that nobody writes over unseen |
| a client for A2A | the door for it, and rules for what may come in |
| | who may do what, and a record of each decision |
