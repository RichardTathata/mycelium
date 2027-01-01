# The contract for integrators

**A fleet that grows the capabilities it lacks, under rules it can show it kept.**

Mycelium is an embedded library for agent fleets with no coordinator. Generic nodes install signed capabilities when demand goes unmet and re-heal what they declared when a provider dies. Where you configure an enforcement point, it checks authority before work runs and records what it decided; a recorded run replays.

You build something **with** Mycelium, and do not change Mycelium itself. This page says what you depend on, what you may rely on, and what you must not do. At the end there is a text for a coding agent in your own project.
If you do not know yet whether Mycelium is for you, read the [questions others had](faq.md) first.

## 1. The dependency

Name a release in your `Cargo.toml`:

```toml
# Everything: shared state, signals, agreement, capabilities, the gateway.
mycelium = { git = "https://github.com/RichardTathata/mycelium", tag = "v2.46.0" }

# Or only shared state and signals. Much smaller, and no HTTP.
mycelium-core = { git = "https://github.com/RichardTathata/mycelium", tag = "v2.46.0" }

# Companions have versions of their own, from the same repository.
mycelium-guardrails = { git = "https://github.com/RichardTathata/mycelium", tag = "mycelium-guardrails-v1.2.0" }
mycelium-reason     = { git = "https://github.com/RichardTathata/mycelium", tag = "mycelium-reason-v0.12.2", features = ["llm", "gateway"] }
```

**Do not use `cargo add mycelium`.** On crates.io, that name belongs to another project that has nothing to do with this one.

| Feature | Gives you |
|---|---|
| none named | `cli`, `gateway` and `consensus`: what most programs want |
| `default-features = false` | no gateway |
| `tls` | certificates between the nodes, and everything that is signed |
| `compliance` | tokens with rights, sign-on, roles and the audit log. It brings `gateway` and `tls` |
| `metrics` | `/metrics` for Prometheus |
| `a2a`, `llm` | the door for A2A agents; prompts that are served as skills |
| `otel` | traces for OpenTelemetry |
| `sim`, `test-util`, `test-frame-filter` | for tests and recordings. **Never in a build that you ship** |

If you set something in the configuration that your build has no code for, the node does not start, and says which feature is missing. [Each setting](../reference/configuration.md) names its feature.

Versions follow SemVer. What the nodes speak to each other has a number of its own, the wire version. Nodes with different numbers form no fleet
([rolling upgrades](../operations/deployment.md#rolling-upgrades)).

## 2. Only what is public

Use the eight handles of `GossipAgent`: `kv()`, `mesh()`, `capabilities()`, `consensus()`, `service()`, `schemas()`, `llm()` and `mcp()`. The queue, the board and the wiki that come with Mycelium are made from
these and nothing else, so they are enough for a good deal. If something you need is missing, open an issue. A fork would leave you alone with it.

## 3. Names in the shared state

All programs of a fleet share one state, and nothing stops a program from writing over another's entries. So **put all keys of your program under one name of its own,** such as `myapp/`. These are taken:

> `grp/` · `sys/` · `consensus/` · `cap/` · `req/` · `cap-group/` · `gcap/` · `mailbox/` ·
> `schemas/` · `tools/` · `agent/` · `svc/` · `log/` · `clog/` · `lock/` · `prompts/` ·
> `skills/` · `manifest/` · `audit/` · `installable/` · `comp/` · `tuple/` · `wiki/` · `ckpt/` ·
> `ckptw/` · `strands/` · `facts/` · `knowledge/` · `mandate/` · `rights/` · `cn/` · `grant/` · `call/` · `faults/` · `sched/`

[The list in the code](../../src/lib.rs) says what each is for, under *KV namespace ownership*. Three more things:

- `ui/` is yours, but only for `ui/viz` and `ui/label`, the address and the name of a page that your node offers. Pages in a browser may be able to read it.
- The library puts your logs under `log/`. So give each log a name that begins with your program's.
- Over HTTP, keys under most of these names can be neither written nor read. The answer is `403 protected_key`. `schemas/`, `manifest/`, `ckpt/`, `ckptw/` and `strands/` are open to whoever holds `kv:read` and `kv:write`.

## 4. What you must not get wrong

- **Call `shutdown()`** on the node, and on every queue, board or wiki that you opened. To drop them is not enough.
- **Stop on SIGTERM too.** Docker, Kubernetes and systemd send that, and not Ctrl-C. This waits for both:

  ```rust
  let stop = mycelium::shutdown::ShutdownSignal::install()?; // inside the Tokio runtime, before start()
  agent.start().await?;
  stop.wait().await?;      // the first SIGINT or SIGTERM
  agent.shutdown().await;  // takes back this node's offers, ends its tasks, writes its state to the disk
  ```

- **Cut large values into pieces.** One that is too large is refused ([share state](../develop/sharing-state.md)).
- **Every node can see every signal.** Who belongs to a group decides who acts on it, and not who can read it. Send nothing secret in one.
- **Shared state is not agreement.** What you read may be a moment old. Where only one answer may stand, ask for [a decision](../develop/agreeing.md).
- **Nothing in the lower layers enforces your rules.** The library notices many mistakes and counts them. To prevent something, check it where it takes effect ([records you can trust](../secure/records-you-can-trust.md)).
- **You cannot mark a node as down.** Each says itself how busy it is.

[Errors, tests and habits](../develop/building-on-it.md) has more.

## 5. Start from a template, not a blank file

`mycelium init <dir> --template <name>` writes a project that runs ([all templates](../../templates/README.md)). If you write a library of your own, take the nearest one of ours as a model:

| You want | Look at |
|---|---|
| work that goes through stages | [`redistribution.rs`](../../mycelium-tuple-space/examples/redistribution.rs), `mycelium-tuple-space` |
| facts that many read and one uses | [`microgrid.rs`](../../mycelium-blackboard/examples/microgrid.rs), `mycelium-blackboard` |
| a memory that is kept and can be searched | [`wiki_chat.rs`](../../mycelium-wiki/examples/wiki_chat.rs), `mycelium-wiki` |

## 6. A text for the coding agent in your project

Put this into the `CLAUDE.md` or `AGENTS.md` of **your** repository, with your own name for `myapp`:

```markdown
## Building on Mycelium (dependency)

- Mycelium is an embedded library without a broker. Use its public API only: the eight handles of `GossipAgent`
  (kv, mesh, capabilities, consensus, service, schemas, llm, mcp). Never reach for internals.
- All our keys are under `myapp/`. Never write under these, they belong to the library: grp/ sys/ consensus/ cap/ req/ cap-group/ gcap/ mailbox/ schemas/ tools/
  agent/ svc/ log/ clog/ lock/ prompts/ skills/ installable/ comp/ tuple/ wiki/ ckpt/ ckptw/
  strands/ facts/ manifest/ audit/ knowledge/ mandate/ rights/ cn/ grant/ call/ faults/ sched/. `ui/viz` and `ui/label` are ours, and pages
  in a browser may read them.
- Always call `shutdown()` on the node and on every companion handle. To drop them is not enough.
- kv() is eventually consistent. Use consensus() only where one answer must stand for all.
- A timeout is not a no: the work may have been done. Repeat only with the same operation id, or where a repeat does no harm.
- Large values are refused: cut them into pieces.
- Every node can see every signal. A group decides who acts on it.
- Before an upgrade read the changelog and the page on what goes away. The compiler does not tell you of every change.
- Models to copy: mycelium-tuple-space, mycelium-blackboard, mycelium-wiki.
```

An agent can also ask the program itself: `mycelium skills get fleet` prints the guide that it should read first.
