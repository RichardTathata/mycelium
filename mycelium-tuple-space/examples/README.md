# The queue with stages: examples

Donated food goes through three stages, and workers take from each when they are free. Nobody hands the work out.

### `redistribution`

Twelve donations, two workers at each stage. The program checks that each donation arrives, and none of them twice.

```bash
cargo run -p mycelium-tuple-space --example redistribution
```

### `redistribution_viz`

The same in a browser, at `http://127.0.0.1:8093/`, until you stop it. You can watch a pile grow and go down again.

```bash
cargo run -p mycelium-tuple-space --example redistribution_viz --features gateway,metrics
```

### `admission`

A burst of work meets a full queue. What is too much is refused and counted, and later work is taken again.

```bash
cargo run -p mycelium-tuple-space --example admission
```

`scrape_fleet_node.rs` and `scrape_worker_node.rs` are no examples. They start the nodes of a real installation.

The toolchain is in the [shared setup](../../examples/README.md#shared-setup). When to use a queue, and how it behaves when a node goes, is in
[share out work](../../docs/develop/coordinating-work.md#a-queue-with-stages).
