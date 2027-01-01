# The Game of Life on 256 nodes

256 nodes in one program each own one cell of the board. They know each other's cells only from the [shared state](../../docs/develop/sharing-state.md). A graphics program
draws the board from the same shared state, and talks to no node.

```bash
cargo run --release -p conway-gpu
```

A window opens with the board, and the terminal prints how fast the nodes agree. Tried on macOS. On other systems it uses Vulkan or DirectX, which nobody has tried here. CI builds it and does not run it. For the
same in the terminal, with 16 by 16 cells: `cargo run --release --example conway`.

One of its libraries, `paste`, is no longer looked after by its author (RUSTSEC-2024-0436). It comes in through the graphics library on macOS, and only this example uses it.
