# mycelium-wasm-host

This crate makes a node into a host: it fetches signed components when somebody needs them, checks them, and runs them in a sandbox. A node that does this from a file is called a stem. The program for it is `mycelium-stem`.

Begin with [a fleet that grows, in fifteen minutes](../docs/examples/first-fleet.md), which needs no compiler, or with [a stem fleet](../docs/guide/tutorials/01-first-stem-fleet.md) in Rust.

| You want to | Read |
|---|---|
| run a stem | [run stems](../docs/develop/a-fleet-that-grows.md#run-stems), and every flag in [the stem](../docs/features/stem.md) |
| publish a component, try it, and replace it | [the life of a component](../docs/operate/capability-lifecycle.md) |
| decide whose code may run, and what it may use | [install only code that you trust](../docs/secure/installing-code-safely.md) |
| write the file | [unit files](../docs/reference/unit-file.md) |
| run a library of components | [artifacts](../docs/operations/artifacts.md) |
| see it work | [the examples](examples/README.md) |

## What a component can do

It gets a request and gives an answer. Besides, it can keep values in a corner of its own, send signals under its own name, and write to the log. [`wit/host.wit`](wit/host.wit) has all of it. There are no files, no network and no
environment. Its memory and the time of each call are limited ([hosted components](../docs/features/hosted-components.md)).

To write one, copy [the sample component of the first example](tests/fixtures/seeds-lookup-component/src/lib.rs). It is built for `wasm32-wasip2`.

## Features

| Feature | Adds |
|---|---|
| `stem` | the programs `mycelium-stem` and `mycelium-artifact` |
| `gateway` | publish a signed line over HTTP, and offer components as MCP tools |
| `llm` | `[[serve]]`: offer a model that was installed |
| `object_store` | a library in `s3://`, `gs://` or `file://` |
| `compliance` | tokens with rights, sign-on, rules, and certificates |

The published `mycelium-stem` has all of them:

```bash
cargo build -p mycelium-wasm-host --features stem,gateway,llm,object_store,compliance --bin mycelium-stem
```

In a program of your own, the parts are `WasmHost`, `InstallableCatalog`, `Provisioner` and `Stem`. Set the trusted keys with `require_provenance` and `bind_publishers` before the first round.

## What this does not establish

- **That a component does the right thing.** The host limits what it can reach. What it does within that is its publisher's affair.
- **That exactly one host installs it.** Each decides by itself, so for a moment there can be one too many.
- **That a command is behind walls everywhere.** That works on macOS, and on Linux with Landlock. Elsewhere such a command is refused.
- **That a real object store works as the stand-in does.** [What is proven](../docs/operations/what-is-proven.md) says what was tried.
