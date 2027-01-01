# seed-library

Three nodes of the Riverside Seed Library, on one machine: a front desk, and two spare machines that run nothing until
the desk asks for something nobody offers. You sign the component they install, with a key you make yourself.

The walk through it, about fifteen minutes with the published programs, is
[a fleet that grows](https://github.com/RichardTathata/mycelium/blob/{{MYCELIUM_TAG}}/docs/examples/first-fleet.md).

| Path | What it is |
|---|---|
| `desk.toml` | the desk: the published `mycelium` node, with its gateway on this machine |
| `stem-a.toml`, `stem-b.toml` | the two spare machines, which run `mycelium-stem` |
| `units/stem.toml` | what a spare machine may run, and whose signature it trusts |
| `seeds-lookup.toml` | the component's description, which `mycelium-artifact publish` reads |
| `library/manifest` | the catalogue, with one line for the component that nobody has signed |
| `ask.json` | the desk's request: it requires `tool/seeds-lookup` |
| `ask.sh` | asks who offers `tool/seeds-lookup`, and calls the tool through the desk |

## What this does and does not show

It shows a fleet that installs a capability because one is missing, from a publisher it trusts, and does so again when
the provider stops. It does **not** show a fleet to run as it is: `profile = "dev"` has no certificates, and anything on
this machine can use the desk's gateway.
