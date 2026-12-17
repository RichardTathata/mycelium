# The external security architecture review of 2026-12-17 — four rows

**Status:** rev 0.1, 2026-12-17. Four rows the maintainer asked for on 2026-12-17. **SR1–SR3 are proposed: awaiting
the maintainer's decision**, not buildable. **SR4 is buildable as an audit**: it reads code and writes findings, and each
gap it finds becomes a row of its own. The scope was read on `main` at `86b679a8` (v2.43.0 plus later merges); nothing
was built or run for this plan. The ids SR1–SR4 were unused in `docs/` when it was written. Rows close on evidence
(verification policy rule 2).

## 0 · Where this plan comes from

An external security architecture review, dated 2026-12-17, of v2.43.0. It was a **documentation-only read**: it worked
from the published documents, ran nothing, and read no code. It **reports no confirmed vulnerability**. Its
recommendations are architectural. This plan takes four of them as rows. The review is not vendored.

**Its other points are already tracked**, and this plan does not repeat them:

- **Replicated state signed by its owner.** This is the owner-signed rule and its inventory
  ([owner-signed-records](../wiki/dev/owner-signed-records.md)), planned by group in the critique plan (CR2–CR5,
  [`external-critique-2026-11-12.md`](external-critique-2026-11-12.md)). The roster half is identity-and-lifecycle §9 O16
  (#1025).
- **Provenance enforced where work runs.** This is `prov.enforcement`, required by both production profiles
  (`src/agent/guarantee.rs:297`, `:339`; `with_provider_enforcement`).

Each row is written as a promise. **An agent promises only about itself, and the gateway promises only what it chose to
expose.** A row says which party makes each promise, what checks it, and which test is seen failing first.

## 1 · What binds every row

- **No claim before its evidence.** No page, including `docs/positioning.md`, `rbac.md`, a feature page or a deck,
  states a row's result before the row meets its exit.
- **The verification policy applies whole.** Entry points are listed with the grep that found them before a fix (rule
  1). Tests are collected by discovery (rule 3). Each PR gets an independent adversarial review (rule 4). The feature page
  changes with the feature (rule 5): SR1 changes [http-gateway](../features/http-gateway.md), and SR3 changes
  [guarantee-report](../features/guarantee-report.md) and [stem](../features/stem.md).
- **Code is canon.** Each row cites the code it starts from. Where a document disagrees with the code, the code is read
  and the document fixed in the same PR.
- **Library, not platform.** No row adds a daemon or a control plane.

## 2 · The rows

<a id="sr1"></a>

### SR1 · Every gateway route closed unless declared public

**State (2026-12-17):** *proposed: awaiting the maintainer's decision.* It is a behaviour change, and
**`deprecations.md` §233 is reserved** for it. #1025 reserves §230–§232; checked against open PRs on 2026-12-17.

**What exists today.** The gateway assembles one router in `run_http_server` (`src/agent/http/mod.rs:356`), in four
parts:

| Part | Where | How it is protected |
|---|---|---|
| The library's `/gateway/*` routes | `mod.rs:401`–`521`, nested at `:537` | `route_layer(gateway_auth)` (`:521`): a bearer, then the scope `required_scope` names for the matched path, deny-by-default `admin` (`src/agent/http/authz.rs:409`, `:551`) |
| `/signals/{kind}`, `/mcp`, `/consensus/{*slot}` | `mod.rs:547`–`554` | the same `gateway_auth` layer (`:553`) |
| `/health`, `/ready`, `/stats`, `/metrics`, `/bulk/{corr_id}` | `mod.rs:522`–`535` | none: public by the M16 edge criterion |
| every router merged by `with_http_routes` (`src/agent/mod.rs:2646`): the companions, A2A (`src/agent/a2a.rs:1935`), the wasm host's artifact door (`mycelium-wasm-host/src/gateway.rs:52`), skillrunner | `mod.rs:565`–`570` | `gateway_auth_if_gateway_path` (`authz.rs:215`–`229`): **a prefix test on the raw request path**. `/gateway/` goes to `gateway_auth`, `/a2a` to `a2a_optional_auth`, `/federation/` to `federation_path_auth`, and **anything else passes** |

So a merged route outside those prefixes is public by construction. `rbac.md:96`–`101` states this as the documented
class `gw.extra_routes_auth`, which `guarantees-and-rule-catalogue.md:171` records as DOC-ONLY. The public set is written
down twice, in `http::PUBLIC_PATHS` (`mod.rs:626`) and `COMPANION_PUBLIC_PATHS` (`mod.rs:641`). The test
`every_listed_public_path_is_mounted_and_public_and_gated_paths_are_not` (`src/agent/http/http_tests.rs:1834`) checks
only the paths those lists name. `rbac.md:224`–`233` says why: "It cannot find a public route nobody listed (axum does
not enumerate a router's routes): that stays a review rule."

**One unlisted public route exists today.** skillrunner mounts `GET /mgmt` (`src/bin/skillrunner/main.rs:259`), its
dashboard page. The page is static and it reads only gated routes, so it exposes nothing sensitive. It is in neither list
and no check found it. This plan found it by reading the code, which is the review rule's limit.

**The promises (who promises what, about whom).**

- **The gateway** promises to answer without a credential only the paths it chose to expose: the **declared public
  set**. For every other route it promises an answer only to a caller holding the route's scope. It no longer infers
  exposure from how a path is spelled.
- **A companion, or an embedder,** promises about its own handlers only. When it hands a route to the gateway it
  declares that route's policy: *public*, *gated by scope S*, or *admitted by its own evaluator* (A2A). A route handed
  over without a declaration is gated, so the default is closed.
- **The operator** decides what is published. The declared public set is logged at start, as it is now (`mod.rs:590`),
  and served from the same table.

**The recommendation.**

1. **A structural default-closed layer.** The merged-router layer is inverted. A request passes without a bearer only
   when its **`MatchedPath`**, the router's own resolution, is in the declared public set. `/a2a` keeps
   `a2a_optional_auth`, and `/federation/*` keeps its federation credential. Every other matched route goes through
   `gateway_auth`. The decision reads `MatchedPath` rather than `request.uri().path()`, so the gate and the router read a
   path the same way. That is SR2's invariant, and it follows the v2.23.0 rule that a gate reads a URL the way the code
   that acts on it reads it (`CHANGELOG.md` 2.23.0; `realignment-repairs.md` R4).
2. **Policy at registration.** A declared-routes builder offers `public(path, handler)`, `gated(path, scope, handler)`
   and `admitted(path, evaluator-policy, handler)`. It yields both the axum `Router` and a **route table** of path,
   methods and policy. A sensitive handler cannot be registered without a policy, because the builder has no way to
   accept one without it. The library's own root routes are registered through it too, so `PUBLIC_PATHS` is derived
   from the table rather than kept beside it. `with_http_routes(Router)` stays, and every route it brings is gated.
3. **The route table is the one CR6 needs.** The critique plan's CR6 and its decision D4
   ([`external-critique-2026-11-12.md`](external-critique-2026-11-12.md) §5) ask for a route table derived from the
   router, so that the C7 bypass matrix and `scripts/check-causal-doors.py` enumerate doors from it rather than from
   hand-kept lists. SR1 builds that table, and CR6 consumes it. The maintainer decides the order: SR1 first, or the two
   together.

**Each surface it touches:**

- **Companions.** `mycelium-tuple-space`, `mycelium-blackboard`, `mycelium-wiki` and `mycelium-reason` mount only
  under `/gateway/`, and so does the wasm host's `/gateway/artifacts/publish`. None of them changes behaviour; whether
  their scopes move from `required_scope`'s table into their declarations is a later choice. `mycelium-agentfacts`
  declares its two `/.well-known/agent-facts*` paths public (`mycelium-agentfacts/src/http.rs:43`, `:46`).
- **A2A.** `/.well-known/agent-card.json` and `/.well-known/agent.json` are declared public. `/a2a` is declared
  *admitted*: it is public at the bearer layer, and an evaluator decides admission (`a2a.admission`;
  `docs/operations/production-readiness.md`).
- **MCP.** `/mcp` is already gated (`mod.rs:549`) and does not change.
- **`/.well-known`** is never made a public prefix. Each path under it is declared one by one.
- **`/bulk/{corr_id}`** is a capability URL, declared public with that reason.
- **The CORS layer** (`mod.rs:577`) keeps answering a preflight before the gate.
- **A gateway with no credential model** (development) still answers every request; `gateway_auth` admits all there,
  and this row changes nothing about that case.
- **skillrunner's `/mgmt`** is either declared public or closed. That is a decision for the maintainer.

**Checkable promises and their tests** (planned, each seen failing first where it can fail):

1. A route merged outside the gated prefixes and not declared public answers 401 without a bearer.
   `an_undeclared_merged_route_outside_the_gated_prefixes_answers_401`: this returns 200 today.
2. A route declared public answers without a bearer, and its handler runs.
   `a_route_declared_public_answers_without_a_bearer`.
3. The public surface equals the table's public set, and every other mounted route answers 401 without a bearer.
   `every_mounted_route_is_in_the_public_set_or_closed`, which enumerates the table, not a list. It replaces the
   listed-only half of today's test.
4. A merged route declared with scope S refuses a bearer without S with 403, naming S.
   `a_merged_route_requires_its_declared_scope`.
5. Under `secure-single-domain`, `gw.extra_routes_auth` becomes a guarantee that resolves *enforced* rather than a
   DOC-ONLY class. Whether it gets an id and joins the profiles is a decision.

**Compatibility.** This is a behaviour change for any embedder that relied on an unlisted public route outside the
prefixes. §233 says how to declare such a route public, and what a mixed fleet sees (nothing: the change is per-node
HTTP only, with no wire change). It is a MINOR. The rbac.md public-surface paragraph is rewritten from "a review rule"
to the table.

**Does not:** decide authorisation beyond the bearer and scope layer (CR6's single door function is its own row); gate
anything on a gateway with no credential model; cover a reverse proxy in front of the node, which normalises paths its
own way (that is the operator's, stated in rbac.md).

**Size:** M. One PR for the builder, the layer and the library's routes. A second for the companions and the docs.

<a id="sr2"></a>

### SR2 · A property test: URL normalisation and authorisation agree

**State (2026-12-17):** *proposed: awaiting the maintainer's decision.* No behaviour change is intended; the row adds
a test. It is buildable on today's code, and stronger after SR1.

**The invariant.** Two request URLs that the router resolves to the same handler get the same authorisation decision.
The URLs may differ by percent-encoding of an unreserved character, `%2F` for `/`, `//`, `/./`, `seg/../`, a trailing
slash, letter case, `;param` segments, a backslash, or `%00`. Resolving to no handler (404 or 405) is always allowed.
Resolving to a handler under a weaker decision never is.

**What exists today.** Every gate except one decides on the router's resolution. `gateway_auth` reads the route's
`MatchedPath` for its scope (`authz.rs:57`–`61`). The exception is the merged-router guard, which decides on the raw
`request.uri().path()` prefix (`authz.rs:220`–`227`). A first reading suggests the two agree today: axum's matcher works
on the raw, undecoded path and does not normalise, and the guard reads that same string. This is **inferred, not run**,
and nothing pins it. The day a normalising layer is added, or a companion mounts a wildcard under a public prefix, the
two can part with no test noticing. v2.23.0 fixed the outbound mirror of this defect, where the egress gate and the HTTP
client parsed a host differently (`CHANGELOG.md` 2.23.0, "The egress gate reads a URL's host the way the HTTP client
does"; `mycelium-core/src/config.rs:1082`, `host_of_url`, with its proptest at `config.rs:5815`).

**Where it lives, and what it drives.** A **proptest in the lib suite**, `src/agent/http/route_normalisation_tests.rs`.
`proptest` is already a dev-dependency (`Cargo.toml:222`). It is not a fuzz target. The CI fuzz job (`.github/workflows/ci.yml:1341`, not run on PRs)
and the in-suite mini-fuzz (`ci.yml:150`) drive synchronous byte decoders (`fuzz/fuzz_targets/wire_decode.rs`,
`capability_decode.rs` and eleven more). This property needs an async runtime and the assembled router, and it should
run on every PR. A failing case is kept in a checked-in regressions file, as `mycelium-tuple-space/proptest-regressions`
does.

It drives **the real axum router with the real auth layers, in process.** The router assembly moves out of
`run_http_server` into a function that returns the `Router` (`mod.rs:356`–`571`). The test sends requests with
`tower::ServiceExt::oneshot`, so no listener is opened. `tower`, with its `util` feature, is added as a dev-dependency if
it is not already reachable. The router is built with a credential model of two scoped tokens, and with a merged
companion-shaped router that has one route under `/gateway/` and one declared public.

The generator takes each route pattern, either from SR1's table or, before SR1, from `PUBLIC_PATHS` plus
`required_scope`'s keys. It instantiates the pattern's parameters and applies one or more of the mutations above. Each
request is sent three times: with no bearer, with a bearer lacking the scope, and with one holding it. The oracle
compares each mutated request with its canonical form. Either the mutated request is unresolved (404 or 405), or it
reaches the same handler (a test-only handler identity in the response) with the same status class.

**Checkable promises and their tests** (planned):

1. `normalised_and_canonical_urls_get_the_same_decision`, the property.
2. `a_fixed_table_of_known_confusions_is_unresolved_or_equal`: the listed forms as explicit cases, so a regression names
   its form.
3. A planted fault is seen failing first. The merged guard is made to read a percent-decoded path, so that `/%67ateway/…`
   reaches a `/gateway/` route through a decoding layer while the guard reads the other spelling. The test must fail,
   and pass again once the plant is removed.

**Does not:** test a reverse proxy's normalisation, which is out of process and the operator's; or change any decision.

**Size:** S–M, mostly the router extraction.

<a id="sr3"></a>

### SR3 · The wasm host's confinement in the production profiles

**State (2026-12-17):** *proposed: awaiting the maintainer's decision.* Requiring new guarantees refuses a node that the
profiles admit today, so it is a behaviour change. **`deprecations.md` §234 is reserved** for it.

**What exists today.** `secure-single-domain` rev 5 (`src/agent/guarantee.rs:267`–`307`) requires 20 guarantees, and
`secure-multi-domain` (`:327`–`356`) adds seven `fed.*` ones. None of them concerns the capability host. The host does
report two guarantees about its **native activations**, registered by `mycelium-stem` before `start()`
(`mycelium-wasm-host/src/bin/mycelium-stem.rs:196`–`198`): `stem.activation_confined`
(`mycelium-wasm-host/src/activation_sandbox.rs:1128`) and `stem.activation_egress` (`activation_egress.rs:1317`). No
profile requires either of them, and nothing reports on the **wasm guest's** confinement.

**What the host grants a guest** (first pass, 2026-12-17):

| Grant | State | Where |
|---|---|---|
| Host functions | `kv.get/set/delete`, `mesh.emit`, `log.info/warn`, plus WASI p2 | `mycelium-wasm-host/wit/host.wit`; linker `host.rs:526`–`529` |
| KV | confined to `comp/{node}/{namespace}/`; absolute paths and `..` refused; written through the node's own `KvHandle`, so signed as the node under `[tls]` | `confine.rs:74`–`85`; `host.rs:281`–`300`; test `a_component_cannot_escape_its_subtree` (`host.rs:899`) |
| Emit | own `comp/{ns}/…` family plus listed kinds; protected and substrate kinds refused and counted | `confine.rs:97`–`…`; `host.rs:65`–`79`; test `host.rs:773` |
| Filesystem | **none**: a WASI context with no preopens | `host.rs:249` (`WasiCtxBuilder::new().build()`). **Built by construction; no test pins it** |
| Environment, arguments | **none**: same context | `host.rs:249`. **No test pins it** |
| Stdio | stdin empty; stdout and stderr discarded (the dependency's default) | `host.rs:249`. **Inferred from the default; not pinned** |
| Sockets | `wasi:sockets` is linked; wasmtime-wasi's default address check refuses every address, and name lookup is off | `host.rs:526`. **Inferred from the dependency's default; not pinned** |
| Clocks, randomness | **granted**: wall and monotonic clocks, and the secure random source, from the default context | `host.rs:249`. Outside the sim seam, so a guest's own time or entropy does not replay. **Not stated anywhere today** |
| Subprocesses | **none**: WASI p2 and the WIT world have no process interface | `wit/host.wit` |
| Node keys | **none directly.** A guest's KV writes are signed by the node, inside its confined subtree only | as KV above |
| Memory | 256 MiB in total per instance, across all its memories | `host.rs:101`, `InstanceLimits` `:119`–`153`; tests `:811`, `:1011`. **Fixed**: `with_memory_limit` (`:270`) is wired neither to `[hosts]` nor to the entry's signed `mem_bytes` |
| Tables | 1 000 000 elements per instance | `host.rs:107`; test `table_growth_is_bounded` (`:1034`) |
| Threads | the threads proposal is not compiled | `host.rs:420`; test `:997` |
| CPU (instructions) | fuel is **opt-in**: `[hosts].fuel_per_call` for agent publishers, `operator_fuel_per_call` for the operator's (absent means unbounded). With neither set, the engine is unmetered | `src/capability_config.rs:1194`–`1222`; `mycelium-wasm-host/src/stem.rs:787`–`788`; `host.rs:383`–`400` |
| Duration | a 5 s wall-clock deadline on every call and on start-up, always on in the stem (`call_deadline_ms = 0` refused). The library can pass `with_call_deadline(None)`. Epoch checks run in guest code only, so a blocking host import is not interrupted | `host.rs:163`, `:436`, `:538`–`543`; `stem.rs:790`; tests `:861`, `:885` |
| CPU share, concurrency | **not found**: each call runs on a `spawn_blocking` thread (`runtime.rs:502`), one instance per install; nothing bounds the threads across installs | — |
| KV write and emit volume | **not found** beyond the per-call fuel and deadline | — |
| Revocation during execution | **not built, by decision**: a revocation refuses new installs and does not stop a running one (critique plan CR7, §5 D9). After a withdraw, an in-flight call finishes on its thread, bounded by the deadline, and its instance is not replaced | `runtime.rs:321`–`324` |

**Can the node report it?** `guarantee.rs` cannot see the host: `mycelium-wasm-host` depends on `mycelium`, not the
reverse. The host already reports through `GossipAgent::register_guarantee` (`src/agent/mod.rs:2895`), which is the
precedent. But a profile that requires a registered id **refuses every node that did not register it**: "a requirement
does not vanish with its registrar" (`guarantee.rs:382`–`398`). Adding `stem.*` ids to the two profiles as they stand
would refuse every embedded node and every `mycelium` binary that hosts no components.

**The recommendation.** The node promises about itself, and the host is part of the node's process, so the node reports
it, in the five-state vocabulary:

1. **Core-declared ids, resolved from what the host attaches.** The ids are declared in `guarantee.rs`, so a profile
   can require them. The host attaches a plain-data summary of its policy before `start()`: per-publisher-class fuel, the
   deadline, the memory and table caps, the threads setting, the WASI grants and the provenance policy.
   `Provisioner::new` (`mycelium-wasm-host/src/provisioner.rs:384`) attaches it itself, so no install path through the
   provisioner can skip it.
2. **The ids.** Candidates, for the maintainer:
   - `host.component_bounded`: memory, table and deadline on; fuel set for every non-operator publisher.
   - `host.component_no_ambient`: no filesystem, environment, network or subprocess, with the clocks and randomness grant
     stated in the promise.
   - `host.install_signed`: `trusted_publishers` non-empty, not `accept_unsigned` (from SR4).
   - The two existing `stem.activation_*` ids, moved to the same core-declared form so a profile can require them.
3. **The five states:**
   - *enforced*: a host is attached and each condition holds.
   - *not_configured*: a host is attached and a condition fails, naming the setting. Examples: `fuel_per_call` absent
     while non-operator publishers are trusted, `accept_unsigned` set, or the deadline off.
   - *not_applicable*: no capability host is attached (an embedded node, or the `mycelium` binary).
   - *not_in_build*: unused, because a build without the host hosts nothing, and *not_applicable* says so truthfully.
   - *not_verifiable_here*: an `ExternalPrerequisite`, `host.os_bounded`, for what only the OS can bound: CPU share and
     the process's memory (cgroup or ulimit).
4. **The profiles.** A revision bump of both profiles requires these ids. A stem under `secure-single-domain` without
   `fuel_per_call` is then refused at start, naming the setting. G12 allows a MINOR to add a requirement met by
   configuration; §234 is the upgrade note.

**Checkable promises and their tests** (planned):

- `a_guest_opening_a_file_or_socket_or_reading_env_gets_nothing`: a fixture component that tries each. This pins the
  WASI defaults, which are unpinned today.
- `a_node_with_no_capability_host_reads_not_applicable`.
- `a_stem_without_agent_fuel_is_refused_under_secure_single_domain`: fails first against today's profile, which admits
  it.
- `the_guarantee_and_the_hosts_behaviour_read_one_policy`: a change of the attached policy moves both, as ER36's
  review required of `stem.activation_confined` (`activation_sandbox.rs:1132`).
- `a_provisioner_attaches_its_host_policy_without_being_asked`.

**Does not:** stop a running guest on revocation (D9 stands); bound CPU share in-process; cover a `WasmHost` an embedder
builds and drives without a `Provisioner`, which stays invisible to the report and is stated as such.

**Decisions for the maintainer:** the id set and names; whether memory becomes configurable (from the signed
`mem_bytes`, or `[hosts]`); whether the clocks and randomness grant is narrowed (a fixed clock, a seeded source) for
replay; whether the profiles' revision also requires `stem.activation_*`.

**Size:** M.

<a id="sr4"></a>

### SR4 · An audit of capability installation against five decisions

**State (2026-12-17):** *buildable, as an audit.* It reads and tests code and writes findings, with no behaviour
change. **Each gap it finds becomes its own row**, in this plan or the plan that owns the surface, and is not fixed in
the audit's PR.

**The five decisions** an install must make:

1. **Integrity**: are the bytes the ones named (digest)?
2. **Authenticity**: who signed the entry?
3. **Authorisation**: may that publisher publish for this capability's namespace?
4. **Confinement**: what may the installed code use? This is SR3's table.
5. **Lifecycle**: are revoked or rolled-back versions refused, and is an install re-evaluated when its publisher is
   revoked?

**Two invariants** besides them:

- **Unmet demand starts discovery and never confers installation authority.**
- **Permission to install is separate from permission to execute.**

**Scope: the code to read.**

- `mycelium-wasm-host/src/catalog.rs`: the entry, its signed message and `verify_provenance`.
- `provisioner.rs`: `require_provenance`, `provenance_ok`, `eligibility`, `provision_round` and the demand and presence
  passes.
- `stem.rs`: staging and the tick.
- `runtime.rs` and `artifact.rs`: verification before instantiation and placement.
- `activation.rs`.
- `gateway.rs`: `POST /gateway/artifacts/publish` under `artifact:publish` (`src/agent/http/authz.rs:532`).
- `src/capability_config.rs`: `[hosts]` and its `validate()`.
- `src/agent/demand.rs`: `req/`.
- The provider-side check for a hosted component's kind: `provider_enforcement::check`.

**Output.** One table, decision → code → test → gap. Each code cell is a `file:line` and each test cell is a test name
or *none*. Each gap is written as a proposed row with its promise and its fail-first test. The table goes in this
section, and a `.log` entry records the pass.

**First pass** (a light read on 2026-12-17, so the audit starts from what is known):

| Decision | Checked where | Test | Known gap |
|---|---|---|---|
| Integrity | `verify_artifact` (`artifact.rs:129`) before instantiation and placement (`runtime.rs:689`, `:1055`) | `provision_fetches_and_verifies_before_instantiating` (`host.rs:703`) | Bytes are **staged before provenance is checked**: the stem stages every entry of a declared kind (`stem.rs:533`–`545`), which is CR7 item 1, planned |
| Authenticity | `verify_provenance` (`catalog.rs:187`) over kind, artifact, requirements and `provides`; `provenance_ok` on both the demand pass (`provisioner.rs:1295`) and the presence pass (`:1435`); the stem refuses an empty `trusted_publishers` unless `accept_unsigned` (`capability_config.rs:1603`) | `require_provenance_refuses_unsigned_but_installs_trusted_signed` (`provisioner.rs:2510`) | The library `Provisioner` with no keys installs anything (`provisioner.rs:675`), which is CR7 item 4, decided (D13). `size_bytes` sits outside the signature and sets the budget and the ranking (owner-signed inventory, `installable/…`), which is CR7 items 1 and 2 |
| Authorisation (namespace) | **not found in a first read.** Any trusted publisher may sign for any `(namespace, name)`. The one exception is `llm-meta`, which is reserved (`provisioner.rs:716`). The operator and agent split (`operator_publishers`) sets fuel only (D19) | — | **New**: no publisher-to-namespace binding. This is the likeliest new row |
| Confinement | SR3's table | SR3's | SR3 |
| Lifecycle | **not found**: the signed message has no sequence, expiry or revocation (`catalog.rs:154`–`168`), and withdrawal is a tombstone | — | CR7 item 3, planned. A revocation does not stop a running install (D9). Whether a restart re-decides a placed install against a changed trust list is **inferred** (each round re-runs `provenance_ok`), not verified |
| Demand never confers authority | the demand pass requires provenance and eligibility before it installs (`provisioner.rs:1295`). Demand (`req/`) is unsigned, and a forged one installs a catalogued entry, bounded by provenance (owner-signed inventory, `req/…`) | — | Holds only while `trusted_publishers` is non-empty. Under `accept_unsigned`, demand plus any gossiped line installs, which is said at start but not refused under a profile (SR3's `host.install_signed`) |
| Install separate from execute | install: publisher trust plus `[hosts]`. Execute: callers reach the installed capability over the mesh | — | **Not found in a first read**: whether a call to a hosted component's kind passes `provider_enforcement::check`. The threat model bounds the provider check to `mcp`, `skill` and listed kinds. The audit answers it |

**Exit:** the table complete over the scope, each cell cited; each gap a proposed row (namespace authorisation, the
execute-side check if absent, restart re-evaluation if absent), or a sentence naming the plan row that already holds it
(CR7); the audit's PR reviewed independently.

**Does not:** fix anything; re-plan CR7.

**Size:** S–M.

## 3 · Sequence

SR4 first: it is buildable and its findings may add rows. SR2 can follow at any time, because it changes no behaviour.
SR1 and SR3 wait on the maintainer's decisions, are each a MINOR, and carry §233 and §234. If SR1 lands, CR6 builds on
its route table.
