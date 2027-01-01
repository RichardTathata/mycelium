# The blackboard: examples

[A microgrid with nobody in charge](../../docs/examples/microgrid.md) shows them as a moving diagram, and walks through the code. Start there.

### microgrid

Surplus from the solar roofs goes onto a board. Everybody reads all of it, and two batteries compete for it: each surplus goes to exactly one.

```bash
cargo run -p mycelium-blackboard --example microgrid
```

### microgrid_viz

The same in a browser, at `http://127.0.0.1:8091/`, until you stop it:

```bash
cargo run -p mycelium-blackboard --example microgrid_viz --features gateway,metrics
```

CI runs the first one, and the second without a browser. The toolchain is in the [shared setup](../../examples/README.md#shared-setup). When to use a board is in
[share out work](../../docs/develop/coordinating-work.md#a-board).
