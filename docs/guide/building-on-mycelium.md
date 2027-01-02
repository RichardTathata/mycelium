# Building on Mycelium — an integrator on-ramp

**Learning path:** [six developer tutorials](tutorials/README.md) connect stem declarations,
acceptance, authority and runtime evidence with runnable examples.

**A fleet that grows the capabilities it lacks, under rules it can show it kept.**

Mycelium is an embedded library for agent fleets with no coordinator. Generic nodes install signed capabilities when demand goes unmet and re-heal what they declared when a provider dies. Where you configure an enforcement point, it checks authority before work runs and records what it decided; a recorded run replays.

You're building a **use case on top of Mycelium** (a coordinator, an agent fleet, a
replication layer), not working on Mycelium itself. This page is your contract: what to
depend on, what you must not break, and the fastest path to working code. It's the
outward-facing counterpart to [`CLAUDE.md`](../../CLAUDE.md) (which is for contributors *to*
the substrate).

New to the project? Read the [FAQ](faq.md) first (is-this-for-me / which-primitive), then
come back here.

---

## 1. The dependency

The supported path here is a **pinned git tag**. [Installation and integration modes](installation.md) explains the Rust embed, SDK gateway and stem choices. Pin a release tag:

```toml
# Full runtime (KV + signals + consensus + capabilities + gateway/MCP/A2A + TLS).
mycelium = { git = "https://github.com/RichardTathata/mycelium", tag = "v2.46.0" }

# Or the minimal substrate — Layers I+II only, ~⅓ the dep tree, no Axum:
mycelium-core = { git = "https://github.com/RichardTathata/mycelium", tag = "v2.46.0" }

# Companion crates — independent version lines, same repo (a git dep on a
# companion resolves the workspace-internal `mycelium` automatically):
mycelium-guardrails = { git = "https://github.com/RichardTathata/mycelium", tag = "mycelium-guardrails-v1.2.0" }
mycelium-reason     = { git = "https://github.com/RichardTathata/mycelium", tag = "mycelium-reason-v0.12.2", features = ["llm", "gateway"] }
```

> **Why git, not `cargo add mycelium`.** The `mycelium`/`mycelium-core` names on
> crates.io belong to an unrelated, dormant 2019 project — they are not this crate.
> Git-tag dependencies bypass the crates.io namespace entirely, so this is the supported
> install path (consistent with the AGPL / library-not-platform stance). Add features to
> the `features = […]` array.

Feature choice on the full crate:
- **`default`** = `cli,gateway,consensus,tls` — most integrators want this.
- **`default-features = false`** drops the gateway and TLS (bare-metal / WASM / no-std host) — and such a build
  refuses `http_port` / `[gateway_tls]` at `start()` rather than ignore them, and a mesh beyond one machine
  unless `allow_plaintext_mesh` is set. Which feature
  each configuration field needs: [`reference/configuration.md`](../reference/configuration.md).
- **`tls`** is mTLS and signed consensus; name it where default features are off. Add **`metrics`** for a Prometheus
  endpoint, **`a2a`** for Agent-to-Agent discovery.
- add **`compliance`** (implies `gateway` + `tls`) for scoped and named gateway tokens, OIDC, the
  tamper-evident audit trail and identity roles — a build without it refuses those settings at start
  rather than ignoring them; **`llm`** for prompt skills over a node-local LLM backend; **`otel`** for
  SkillRunner's OpenTelemetry span export. **`sim`** (the replay seams), **`test-util`** and
  **`test-frame-filter`** (the frame filter the lock-lifecycle tests drop frames through) are for recording and tests,
  never a shipped build.
- Depend on **`mycelium-core`** directly only for a minimal embed that needs LWW-KV +
  the scoped event mesh but *not* RPC, consensus, capabilities, or the gateway.

**SemVer / wire:** the crate follows SemVer; the gossip **wire format** is versioned
separately (`WIRE_VERSION`, currently 13). A node speaks one version and refuses every other, so nodes built from
releases of different wire versions form no fleet together — see
[deployment § Rolling upgrades](../operations/deployment.md#rolling-upgrades). Never enable the `fuzz-internals` feature
in application code — it is explicitly **not** part of the stable API.

## 2. The composability contract — public API only

Every companion crate (`mycelium-tuple-space`, `-blackboard`, `-wiki`, `-agentfacts`,
`-wasm-host`) is built **entirely on Mycelium's public API — no internal access**. That
dependency line is the composability proof, and it's the contract for *your* crate too: if
you find yourself wanting a `pub(crate)` internal, that's a signal to reach for a different
public primitive (or open an issue), not to fork. Your use case is *another companion* — the
substrate is meant to be extended from outside, not patched from within.

Your public toolkit is the eight sub-handles off `GossipAgent`: `kv()`, `mesh()`,
`capabilities()`, `consensus()`, `service()`, `schemas()`, `llm()`, `mcp()`. See the
[crate-root doc](../../src/lib.rs) (`GossipAgent`) for the full surface and
[00-concepts.md](00-concepts.md) for the model.

## 3. KV namespace — reserve your own prefix

The KV store is **one shared substrate** and ownership is *promise-strength, not
mechanism-strength*: any node can write any key and LWW will accept it — nothing stops a
collision, so the discipline is yours to keep. The substrate and its layers own these
prefixes; **do not write under them:**

> `grp/` · `sys/` · `consensus/` · `cap/` · `req/` · `cap-group/` · `gcap/` · `mailbox/` ·
> `schemas/` · `tools/` · `agent/` · `svc/` · `log/` · `clog/` · `lock/` · `prompts/` ·
> `skills/` · `manifest/` · `audit/` · `installable/` · `comp/` · `tuple/` · `wiki/` · `ckpt/` ·
> `ckptw/` · `strands/` · `facts/` · `knowledge/` · `mandate/` · `rights/` · `cn/` · `grant/` · `call/` · `faults/` · `sched/` (the full authoritative table
> with per-key semantics is in
> [`src/lib.rs`](../../src/lib.rs) → *KV namespace ownership*). One prefix is **yours but read by the substrate**:
> `ui/` — write `ui/viz` and `ui/label` to advertise your node's own page, and put nothing else there, because a
> gateway answers values under `ui/` to the browser origins it lists (`gateway_cors_origins`). Note `log/` in particular:
> `KvHandle::append` writes `log/{stream}/…`, so give your streams an app-scoped name —
> don't write raw `log/` keys. The gateway's raw KV routes hold the same line in both directions: they write and
> read application keys only, and answer `403 protected_key` for a key under an owned prefix
> ([deprecations §99](deprecations.md)).
>
> Companion claims: `tuple/` (`mycelium-tuple-space`) · `wiki/` (`mycelium-wiki`) ·
> `installable/` + `comp/` (`mycelium-wasm-host`) · `facts/` (per-field AgentFacts CRDT,
> `mycelium-agentfacts`) · `ckpt/` + `ckptw/` (checkpoint index rows,
> `langgraph-checkpoint-mycelium`) · `strands/` (Strands session rows, `strands-session-mycelium`; before it writes a message index or a
> record version it takes a **session claim** on it, a consensus write (`consistent_set`) a quorum decides, so
> no node writes over what it has not seen — [its README § Claims](../../strands-session-mycelium/README.md#claims-nothing-is-written-over-what-this-node-has-not-seen);
> a different thing from the namespace claims this list names, [glossary](00-concepts.md#claim)) ·
> `log/reason/` (trace substreams, `mycelium-reason`). The
> `reason/blob-cache` **capability** marks blob-tier providers (`mycelium-reason`).

Pick a distinct top-level prefix for your app's state (e.g. `myapp/…`) and keep all your
writes under it. Companions follow this: the tuple space owns `tuple/…`, so yours owns
something else.

## 4. Invariants you must respect

These are the ones an integrator (or an agent generating integration code) gets wrong:

- **Call `shutdown()`** on the agent and on any companion handle with background loops
  (curators, primaries). Drop alone does not stop tasks — it can leak an `Arc` cycle.
- **In a long-running process, wait for SIGTERM too** — `docker stop` and a Kubernetes pod stop send
  SIGTERM, which a `tokio::signal::ctrl_c()` wait never sees. `mycelium::shutdown::ShutdownSignal` is the
  one the node binary and `mycelium-stem` use: SIGINT or SIGTERM, a second one exits at once with
  `128 + signal`. Install it before `start()`, so a stop during startup is a stop and not a kill; leave it out
  of an interactive program whose Ctrl-C should keep its default. What the operator then sees:
  [deployment.md § Stopping a node](../operations/deployment.md#stopping-a-node).

  ```rust
  let stop = mycelium::shutdown::ShutdownSignal::install()?; // inside the Tokio runtime, before start()
  agent.start().await?;
  stop.wait().await?;      // the first SIGINT or SIGTERM
  agent.shutdown().await;  // retracts this node's advertisements, drains tasks, takes the final WAL snapshot
  ```
- **KV writes are size-gated** (`framing::MAX_KV_WRITE_BYTES`). Chunk large state yourself;
  an oversized frame is dropped, not fragmented.
- **Signals flood; boundaries scope.** Forwarding is *unconditional* — only whether a node
  *acts* on a signal is scoped by its `Boundary`. Don't design as if non-members never see a
  signal; design as if they see it and ignore it.
- **Consistency is opt-in.** `kv()` is eventually consistent (LWW + HLC). Reach for
  `consensus()` (`consistent_set`/`consistent_get`/lock) only where you truly need
  linearisability — [04-consensus.md](04-consensus.md).
- **Don't ask Layer I to enforce a higher-layer law.** The substrate detects and makes
  violations legible (tripwires, counters); it does not prevent them. Build the same way.
- **Opacity is emergent.** You don't mark a node down; nodes advertise load and peers route
  around them.

Deeper: [14-patterns-and-pitfalls.md](14-patterns-and-pitfalls.md),
[09-security.md](09-security.md) (the gateway has no auth by default and so serves only loopback — a non-loopback `http_addr`
with no credential refuses to start unless `gateway_allow_unauthenticated` is set; front it with
mTLS/a proxy on untrusted networks).

## 5. Start from a template, not a blank file

Your use case almost certainly resembles one of the shipped companions. **Clone the nearest
one** — each is a complete, CI-gated crate built only on the public API:

| Your shape | Template |
|---|---|
| Staged pull-based pipeline | [`redistribution.rs`](../../mycelium-tuple-space/examples/redistribution.rs) / `mycelium-tuple-space` |
| One shared pool of facts, many readers | [`microgrid.rs`](../../mycelium-blackboard/examples/microgrid.rs) / `mycelium-blackboard` |
| Durable, curated, queryable memory | [`wiki_chat.rs`](../../mycelium-wiki/examples/wiki_chat.rs) / `mycelium-wiki` |

Read order: [FAQ](faq.md) → [00-concepts.md](00-concepts.md) → the nearest companion's
`src/lib.rs` (it shows the sub-handle idioms end to end) → its example.

---

## 6. Drop-in `CLAUDE.md` snippet for your project

If your project is agent-driven, paste this into *your* repo's `CLAUDE.md` so your assistant
inherits the contract without reading everything:

```markdown
## Building on Mycelium (dependency)

- Mycelium is a broker-less embedded substrate; we build on its **public API only**
  (the eight `GossipAgent` sub-handles: kv/mesh/capabilities/consensus/service/schemas/
  llm/mcp). Never reach for crate internals — pick a different public primitive instead.
- **Our KV keys live under `myapp/…`.** Never write under the substrate's reserved
  prefixes: grp/ sys/ consensus/ cap/ req/ cap-group/ gcap/ mailbox/ schemas/ tools/
  agent/ svc/ log/ clog/ lock/ prompts/ skills/ installable/ comp/ tuple/ wiki/ ckpt/ ckptw/
  strands/ facts/ manifest/ audit/ knowledge/ mandate/ rights/ cn/ grant/ call/ faults/ sched/ (authoritative table: mycelium
  `src/lib.rs` → KV namespace ownership). `ui/` is ours to write — `ui/viz`, `ui/label` only — and browser-readable
  where a gateway lists an origin.
- **One compatibility rule, Rust's definition.** The substrate ships compatible additions on the
  2.x line: a public field or type never changes shape. When a verb's answer gains meaning (the
  contracts axis: a typed receipt beside today's `bool`), the new representation is
  added *beside* the old and removal waits for the `3.0.0` ledger. Read the entry, adopt the
  replacement, keep compiling. **Do not rely on the compiler to tell you**: only some of the ledger
  is marked `#[deprecated]`, so the notice is [the deprecations page](deprecations.md) rather than a
  build warning — read it before an upgrade. The contract itself:
  `docs/design/contracts-receipts.md`; the authoritative ledger,
  `docs/plans/v3-contracts-axis.md` §6.6.
- Always `shutdown()` the agent + any companion handle (background loops won't stop on
  drop). KV writes are size-gated (chunk large values). Consistency is opt-in — default
  to eventually-consistent kv(); use consensus() only where linearisability is required.
- Signals flood unconditionally; a node's Boundary only decides whether it *acts*. Don't
  assume non-members never receive a signal.
- Template to copy: the mycelium-{tuple-space,blackboard,wiki} companion closest to our
  use case — each is a full crate built entirely on the public API.
```

(Replace `myapp` with your prefix.) For the substrate's own internals, point your agent at
Mycelium's [`docs/wiki/`](../wiki/wiki.md) — but for building *on* Mycelium, this page and a
companion crate are all you need.
