# Start here

A fleet made with Mycelium grows a capability that it lacks. Somebody asks for it, a generic node installs the signed
component, and when that node stops another one takes over. Nobody gives the order.

## 1. Watch it

[A stem fleet grows the capability it lacks, and re-heals it](examples/first-stem-fleet.md) opens with a moving
diagram of six steps. It takes a minute and needs nothing installed.
[How to read the diagrams](examples/reading-the-diagrams.md) explains the signs.

## 2. Run it

Choose one:

- **You have no Rust toolchain.** [The first hour](guide/tutorials/07-the-first-hour.md) uses the published program:
  a project in your language, a call that is refused, a grant, and a lost answer that is recovered.
- **You have Rust.** From a copy of the repository:

  ```bash
  cargo run -p mycelium-wasm-host --example first_stem_fleet
  ```

  Four lines that begin with `PASS:` tell you that the fleet installed the component, answered a call, and restored
  what it lost. [Installation](guide/installation.md) lists what you need.

## 3. Go on

[The journey](journey/README.md) takes you through the rest in ten chapters. If you are here for one thing only, go
to [Developer](develop/README.md), [Operations](operate/README.md), [Security](secure/README.md) or
[Audit](audit/README.md).
