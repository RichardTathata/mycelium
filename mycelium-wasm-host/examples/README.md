# Hosting components: examples

| Example | What it shows | Command |
|---|---|---|
| [`first_stem_fleet`](first_stem_fleet.rs) | three hosts, one signed component, and a second copy that comes back when one host stops. [Its page](../../docs/examples/first-stem-fleet.md) | `cargo run -p mycelium-wasm-host --example first_stem_fleet` |
| [`why_not_installed`](why_not_installed.rs) | two hosts that do not install, and say why. [Its page](../../docs/examples/why-not-installed.md) | `cargo run -p mycelium-wasm-host --example why_not_installed` |
| [`repair_manuals`](repair_manuals.rs) | a file with a command that sets it up behind walls, and a publisher who may provide only some names. [Its page](../../docs/examples/repair-manuals.md) | `cargo run -p mycelium-wasm-host --example repair_manuals` |

`repair_manuals` needs `python3`, and macOS or Linux 6.7 or later with Landlock. The others need only the [shared setup](../../examples/README.md#shared-setup). The
first build takes some minutes. CI runs all three. The keys in them are for the examples: never use them elsewhere.

With a new directory as its argument, `first_stem_fleet` writes down what was declared and what was there. [Another program compares the two](../../docs/audit/declared-versus-observed.md#try-it).
