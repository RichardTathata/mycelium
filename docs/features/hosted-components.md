# Hosted WASM components

## What it is

`mycelium-wasm-host` runs a capability shipped as a WASM component, sandboxed in the node's own process by wasmtime and
pulled by content address. A component reaches the node only through the imports of its WIT world — a confined KV, a
confined emit, a log — never the node's own handles: its KV lives under `comp/{node}/{namespace}/…`, a subtree it cannot
leave, and it may emit only kinds under `comp/{namespace}/…` (or kinds the host listed for it) and never a protected
RPC kind, nor one of the substrate's own kinds (`consensus.*`, `sys.*`, `invoke.bulk`, `tuple.{ns}.store`) or an RPC reply kind —
refused even when listed ([deprecations §103](../guide/deprecations.md)) — because an emit from inside the process would reach that kind's handlers past the door that checks
authority. Each instance has a memory cap (the total across all its linear memories), a bound on its table elements,
and a wall-clock deadline per call; where `fuel_per_call` or
`operator_fuel_per_call` is set, fuel is metered by who signed the entry, and with neither set nothing is metered;
and guest code runs on a blocking thread, never on the node's async workers. The engine compiles only proposals inside
wasmtime's security policy: the threads proposal (shared memories, atomics) is refused at compile
([deprecations §200](../guide/deprecations.md#200-the-wasm-host-runs-on-wasmtime-51-wide-arithmetic-compiles-again-threads-are-refused-the-memory-cap-is-the-instances-total-and-the-hosts-floor-is-rust-197-2420)).

## When to use it, and when not

- **Use it when** a capability is small, portable code that should arrive as data and run anywhere a host can load it —
  a tool, a transform, a policy check — including one an agent wrote.
- **Not when** it needs the network, the filesystem or a native runtime: the world gives none of them, and a
  [declared activation](declared-activation.md) of a blob is the path for a native runtime.

## Turn it on

This feature is turned on in code, or by a [stem](stem.md) with `"wasm-component"` in `[hosts].kinds` — a stem without it
neither installs nor stages a component (`kind_not_declared`); `wasmtime` is confined to this crate and never enters
`mycelium` or `mycelium-core`.

- `[hosts]` ([unit-file § hosts](../reference/unit-file.md#hosts)): `fuel_per_call` for entries an agent signed,
  `operator_fuel_per_call` for the operator's own keys, `call_deadline_ms` (default 5 s) for every call, and
  `memory_limit_bytes` (default 256 MiB; `0` and above 4 GiB refused) for each instance's memory. An entry's signed
  `mem_bytes` is a request honoured only downward — the instance's limit is the lesser of the two, `0` gets the cap —
  and an entry asking for more than the cap is refused at election (`prov.eligible`, reason `memory_cap`), never
  installed with less memory than it signed for.
- In code, [`WasmHost::new`](../../mycelium-wasm-host/src/host.rs) and a [`HostState`](../../mycelium-wasm-host/src/host.rs)
  per component, with [`with_protected_kinds`](../../mycelium-wasm-host/src/host.rs) for the node's own
  `protected_rpc_kinds` — only the built-in protected kinds are refused without it; the provisioner's runtime passes the
  node's list — and [`with_emit_kinds`](../../mycelium-wasm-host/src/host.rs) for further kinds (not settable from a
  unit file), and a memory cap of `DEFAULT_MEMORY_LIMIT_BYTES` (256 MiB) unless set with `with_memory_limit`. The cap
  is the instance's total across its linear memories, since a component can hold several. Its tables are bounded at
  `DEFAULT_TABLE_ELEMENTS_LIMIT` (1 000 000 elements) in total. A grow past either bound answers -1, and an initial
  allocation past it refuses instantiation. A GC heap allocation counts toward the same memory total, and a refused
  one traps with `GC heap out of memory` instead of answering -1.
- The world is [`mycelium-wasm-host/wit/host.wit`](../../mycelium-wasm-host/wit/host.wit).
- `a_component_cannot_emit_a_protected_kind_but_can_emit_in_its_own_namespace`, in
  [`mycelium-wasm-host/src/host.rs`](../../mycelium-wasm-host/src/host.rs).

## See it work

The [example index](../../examples/README.md#the-capability-matrix) lists
[`mcp_toolgrowth`](../../examples/README.md#the-capability-matrix): an agent needs a tool nobody offers, a dark tool host
installs a WASM component that arrives over the mesh, and the component is bridged as an MCP tool. CI runs it.

## What it guarantees, and what it does not

- **Rule:** [`host.emit_admission`](../reference/rule-catalogue.md#hostemit_admission), revision 2 — `admitted`,
  or refused `protected_kind` (protected work, one of the substrate's own kinds, an RPC reply kind — each listed or
  not), `foreign_kind` or `malformed`; a refused emit is dropped and counted
  (`mycelium_wasm_host_emits_refused_total{reason}`).
- **Guarantees** (SR3, [external security review](../plans/external-security-review-2026-12-17.md#sr3)):
  [`host.component_bounded`](../reference/guarantee-catalogue.md#host.component_bounded) — memory and table caps, a
  call deadline of at most 60 s, no threads, fuel for every non-operator publisher;
  [`host.component_no_ambient`](../reference/guarantee-catalogue.md#host.component_no_ambient) — no filesystem,
  environment, network or subprocess, with the clocks and the random source **granted** and said so;
  [`host.install_signed`](../reference/guarantee-catalogue.md#host.install_signed) — a named publisher key, not
  `accept_unsigned`; [`host.install_namespaced`](../reference/guarantee-catalogue.md#host.install_namespaced) — a signed
  line installs only inside its key's binding (`[hosts].publisher_namespaces`, SR5; a trusted key no binding names is
  refused (its [upgrade note](../guide/deprecations.md#243-a-trusted-publisher-key-no-binding-names-is-refused-2450-1060-sr5)), so rev 2 reads *enforced* on every signed host;
  both production profiles require it since rev 8 / rev 4, [upgrade note](../guide/deprecations.md#246-the-production-profiles-require-hostinstall_namespaced-2450-1076), [signed catalogue](signed-catalogue.md)); and the external prerequisite
  [`host.os_bounded`](../reference/guarantee-catalogue.md#host.os_bounded) — the process's CPU share and memory, which
  only the OS bounds. The node reports them from the plain-data policy the agent that owns the host attaches **before
  `start()`** (`GossipAgent::attach_host_policy`; after it, refused by name and counted); a stem attaches it from its
  `[hosts]` (`mycelium_wasm_host::attach_before_start`, which `mycelium-stem` and its `--doctor` run). With nothing
  attached — an embedded node, the `mycelium` binary, a stem with no `[hosts]` — each reads `not_applicable`, and
  without `wasm-component` in `[hosts].kinds` the two component ids do.
- **The production profiles require the four node-enforced ids** — `secure-single-domain` rev 8 and
  `secure-multi-domain` rev 4 (the three since rev 7 / rev 3, [upgrade note](../guide/deprecations.md#234-the-capability-hosts-confinement-2440-sr3); `host.install_namespaced` since rev 8 / rev 4, [upgrade note](../guide/deprecations.md#246-the-production-profiles-require-hostinstall_namespaced-2450-1076)),
  [guarantee report](guarantee-report.md). A stem under either is refused at `start()` without `[hosts].fuel_per_call`
  where a non-operator publisher is trusted, with `accept_unsigned`, or with `call_deadline_ms` above 60 000, naming the
  guarantee and the setting; a node that hosts nothing reads them `not_applicable` and starts. `host.os_bounded` is not
  required: no node can verify it from inside. Under either profile `Provisioner::new` on a node with no policy attached
  is refused by name.
- **What the guest's WASI context grants, and how it is pinned.** No preopened directory, no environment or arguments,
  and no network: a socket is refused by **two locks**, both off — wasmtime-wasi 51 lets a guest use a socket only when
  the address check admits it (`inherit_network` or a `socket_addr_check`) **and** the protocol is allowed
  (`allow_tcp` / `allow_udp`), so either alone still refuses; name lookup is off (`allow_ip_name_lookup`). Each is pinned
  by `a_guest_opening_a_file_or_socket_or_reading_env_gets_nothing`
  ([`tests/ambient.rs`](../../mycelium-wasm-host/tests/ambient.rs)), seen failing on each plant. **Stdio is the
  dependency's default and is not pinned:** stdin empty, stdout and stderr discarded, as wasmtime-wasi's
  `WasiCtxBuilder` leaves them; a later wasmtime-wasi that changed the default would change it unasserted. The wall and
  monotonic clocks and the secure random source are granted, and a test pins that they are
  (`the_clocks_and_randomness_grant_is_as_stated`).
- **Not built (SR3's stated limits):** a `WasmHost` an embedder drives without a `Provisioner` and without attaching a
  policy stays invisible to the report (`not_applicable`); a late `Provisioner::new` outside the production profiles is
  warned and counted, and the node reads `not_applicable` while it hosts; CPU share is not bounded in-process; a guest's
  own clock and entropy do not replay; a revocation does not stop a running guest (CR7's D9).
- **How a hosted capability is called.** By a member: `rpc_call` on `cap.invoke/{namespace}/{name}`. Over HTTP:
  as a tool through `/mcp` (`mcp:invoke`, the preflight), for a capability in the `tool` namespace, which the
  runtime bridges. The gateway's raw routes and streams refuse the kind `403 protected_kind`
  ([deprecations §103](../guide/deprecations.md)): `rpc/call` reached the serve loop under `mesh:write` alone, and
  a tap read every invocation's arguments. **Not built:** a gateway route to a hosted capability outside the
  `tool` namespace.
- **At a provider with enforcement on, a member's direct call is decided before the component runs** (2.41.0,
  [deprecations §108](../guide/deprecations.md#108-an-enforcing-provider-decides-a-hosted-capabilitys-kind-capinvokensname-2410-the-decision-of-2026-11-14)):
  a `tool/{name}` component as the tool it is (`tools/call` on `tool:{name}@{node}`), any other as `cap.invoke` on
  `cap:{namespace}/{name}@{node}` — [provider enforcement](provider-enforcement.md). The bridge hands a tool call
  the MCP door admitted to the component inside the process: it is not a second call, and it is not a signal a
  receiver on the kind sees. With enforcement off, and no cohort budget, a direct call is not decided.
- **A cancellable rule over a hosted component refuses every call, until I4's PR 3** ([§110](../guide/deprecations.md)):
  a begun guest call is never interrupted, so a cancel could not stop it; the provider answers `door_cannot_stop`
  (`hosted_capability` for a direct call, `unstoppable_mcp_tool` for the bridge, which the host registers with
  `register_mcp_tool_unstoppable`). Under any other rule nothing changes.
- **A retired install stops serving, and a call it is running is answered** (ER5, R14-01). Each install's serve loop
  holds the receiving end of a retire channel, checked ahead of the next request; `Installed::uninstall`,
  `Installed::retire` and dropping the install all close it, and nothing aborts the loop. The call already running
  finishes (bounded by the deadline) and is answered. What was still queued is answered three ways: a request
  awaiting a deferred provider check (`gateway` with `tls`) is refused `authority_not_established` as the receiver
  drops; a bridged MCP tool call gets an immediate error, *the component is no longer served*; a mesh request
  already queued at the receiver is not answered, so its caller times out (`DeliveryUnknown`, never a negative).
  `retire` is what a stop or a dropped provisioner does — stop serving, keep
  placed bytes; `uninstall` is a withdraw — stop serving and remove them. An `Installed` written outside this crate
  must stop serving when dropped (the trait's doc); `retire` defaults to dropping it.
- **One receiver per name from one provisioner** (ER4, R12-01): a call on `cap.invoke/{namespace}/{name}` is delivered
  to every receiver on the kind, so the provisioner runs one build per name — a second line for the name waits until
  the first build's entry leaves its map — and one call runs on one component. A `tool/{name}` build is bridged as
  one MCP tool for the same reason, and **only into a vacant name** (SR10, [§236](../guide/deprecations.md)): a name
  the node already serves — the operator's `[[mcp_bridge]]`, the application's native tool, a gateway-hosted tool —
  keeps its holder; the bridge is refused, counted (`mycelium_artifact_tool_name_held_total`), logged and recorded
  (`prov.activation` rev 4, `tool_name_held`), and the install still serves `cap.invoke/tool/{name}`
  (`an_installed_tool_does_not_take_a_name_the_node_already_serves`, `an_installed_tools_refused_bridge_is_counted`).
  A reinstall or upgrade of the same tool still bridges while its predecessor is withdrawing: the catalogue's own
  earlier registration does not hold the name — "own" is by name, per provisioner, so any catalogue line providing
  `tool/x` is the same tool, as one build per name has it (`a_reinstalled_tool_still_bridges_its_name`, `runtime.rs`).
  The installed tool's registration yields to the operator: a declared `[[mcp_bridge]]` registers over it, whichever
  came first, and serves the name ([mcp-tools](mcp-tools.md)). **Not built:** the guard is per provisioner; a receiver on the same kind
  registered by other code, or by a second provisioner on the node, still receives the call.
- **An install serves only once its reservation is confirmed** (ER5-F1): the WASM runtime's `install` returns an
  install that serves nothing; the provisioner's completion hold calls `Installed::activate` — the receiver, the serve
  loop and a `tool/{name}` build's MCP tool — and advertises, in one hold, only when the reservation is still the
  install's own and the provisioner open. A stem stopped with an install in flight and replaced by a new stem: the old
  install, finishing late, is retired without ever being activated, so it never answers beside the new build and
  writes no `tools/{name}/{node}` (`a_stale_install_never_serves_before_its_hold_retires_it`). Code that calls
  `ArtifactRuntime::install` itself calls `activate` to start serving.
- **Not built:** a component's resource use beyond memory, wasm tables, fuel and the deadline. Component-model
  resource handle tables (`resource.new`) are bounded only by fuel and the deadline. Also not built: a guest-to-guest boundary beyond the
  per-component namespace; anything but what the world imports — the host is only as safe as wasmtime, which is why
  its advisories are releases here. A call past its deadline or fuel is stopped and recorded by name.
- **Evidence:** the ledger rows
  [a hosted guest call is bounded in wall-clock time](../operations/what-is-proven.md#guest-call-bounded-in-wall-clock-time)
  and [a looping entry is stopped at its fuel budget](../operations/what-is-proven.md#looping-entry-stopped-at-fuel-budget).

## Go deeper

- **Guide:** [16 § Agent-authored functions](../guide/16-guardrails.md#agent-authored-functions-the-legitimate-uses-of-dynamic-load).
- **Runbook:** [artifacts § Trust and provenance](../operations/artifacts.md#trust--provenance) for fuel by publisher.
- **Design:** the crate's [README](../../mycelium-wasm-host/README.md) (the host ⇄ component boundary) and
  [`design/artifact-library.md`](../design/artifact-library.md).
- **Code:** [`mycelium-wasm-host/src/host.rs`](../../mycelium-wasm-host/src/host.rs) and
  [`confine.rs`](../../mycelium-wasm-host/src/confine.rs).
