# Templates: what `mycelium init` writes

`mycelium init <dir> --template <name>` gives you a project that runs. Change it from there.

| Template | You need | What it shows |
|---|---|---|
| [`seed-library`](seed-library/README.md) | the published programs | somebody asks for something that nobody offers, and a spare machine installs it ([the first example](../docs/examples/first-fleet.md)) |
| [`governed-call`](governed-call/README.md) | Rust | a rule at the node that does the work allows one call, refuses another, and keeps a record of both |
| [`governed-call-py`](governed-call-py/README.md) | the published programs, Python | an agent in Python offers something and writes a value, and another one without the right to write is refused |
| [`two-domains`](two-domains/README.md) | Rust | two organisations, each with a fleet of its own, call each other across a border |

Most have the same parts: `node.toml` is the configuration of the node, which `mycelium doctor` reads. In `units/` stands what each program offers and needs, in `skills/` the text of prompts. The program itself is
`src/main.rs`, `main.py` or `ask.sh`.

These directories are the source. CI builds and runs each as a project, and the program `mycelium` carries a copy of them in itself. `{{MYCELIUM_TAG}}` in a file is replaced by the release of the program that writes it.
