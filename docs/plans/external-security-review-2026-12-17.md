# The external security architecture review of 2026-12-17 — four rows

**Status:** rev 0.8, 2026-12-24. **Every row, SR1–SR10, is closed on evidence.** Rev 0.8 records SR5's refusal half released in v2.45.0, and marks the evidence rows of SR5's counting phase it superseded. Rev 0.7 (2026-12-21) records SR5's refusal half, its dated follow-up (#1060), *built* (#1075, `deprecations.md` §243): a trusted key no binding names is refused `namespace_not_bound` at every door. Rev 0.6 records **SR5**, the last, *closed on evidence* (2026-12-20, #1058 and #1059), with the refusal of an unbound publisher key left as a dated follow-up for the next release (§SR5, *not built*). Rev 0.5 records the decisions on **SR5–SR10**, taken 2026-12-19 by the lead under the maintainer's delegation of plan decisions, each checked against the architecture and Promise Theory: **all six were *buildable***, each on its row's recommendation, SR7 as option (b); **all six are since *closed on evidence*** (2026-12-19, #1051 and #1052; 2026-12-20, #1055, #1056, #1057, #1058 and #1059); built SR9, SR10, SR6, SR7, SR8, then SR5 (§3). Rev 0.4 records SR4's audit: **SR4 is *closed on evidence*** (2026-12-19), and its
gaps add six *proposed* rows, **SR5–SR10**, each waiting on the maintainer's decisions (§SR4). Rev 0.3 records the maintainer's decisions of 2026-12-18, which accept all of SR1's
and SR3's recommendations: **SR1 and SR3 are *buildable*** (decided 2026-12-18), SR1 first, and each row's decisions
list now reads *Decided 2026-12-18*. Rev 0.2 took #1031's independent review: SR4's install and execute split was already built; SR3 attaches from `[hosts]` before `start()`; SR2's plant needs a normalising layer; SR1 supplies only the HTTP half of CR6's table. Four rows the maintainer asked for on 2026-12-17. **SR2 is
*buildable*** (decided 2026-12-18 by the lead, under the maintainer's delegation of plan decisions: a property test
with no behaviour change needs no maintainer decision). **SR4 is buildable as an audit**: it reads code and writes findings, and each
gap it finds becomes a row of its own. The scope was read on `main` at `86b679a8` (v2.43.0 plus later merges); nothing
was built or run for this plan. The ids SR1–SR4 were unused in `docs/` when it was written. Rows close on evidence
(verification policy rule 2).

## 0 · Where this plan comes from

An external security architecture review, dated 2026-12-17, of v2.43.0. It was a **documentation-only read**: it worked
from the published documents, ran nothing, and read no code. It **reports no confirmed vulnerability**. Its
recommendations are architectural. This plan takes four of them as rows. The review is not vendored.

**Each recommendation and its outcome**, so the summary can be checked:

| The review recommends | Outcome |
|---|---|
| Every gateway route closed unless declared public | **SR1** (closed on evidence 2026-12-18, #1038, #1039 and #1042) |
| URL normalisation and authorisation proven to agree | **SR2** (closed on evidence 2026-12-19) |
| The capability host's confinement in the production profiles | **SR3** (closed on evidence 2026-12-19) |
| Capability installation checked against integrity, authenticity, authorisation, confinement and lifecycle | **SR4** (closed on evidence 2026-12-19, an audit); its gaps are **SR5–SR10** (decided 2026-12-19; all six closed on evidence, SR5 last on 2026-12-20) and CR7, D9 and CR4 |
| Replicated state signed by its owner | **Already tracked**: the owner-signed rule and its inventory ([owner-signed-records](../wiki/dev/owner-signed-records.md)), planned by group in the critique plan (CR2–CR5, [`external-critique-2026-11-12.md`](external-critique-2026-11-12.md)). The roster half is identity-and-lifecycle §9 O16, proposed in #1025 |
| Provenance enforced where work runs | **Already tracked**: `prov.enforcement`, required by both production profiles (`src/agent/guarantee.rs:297`, `:339`; `with_provider_enforcement`) |

Nothing was declined.

Each row is written as a promise. **An agent promises only about itself, and the gateway promises only what it chose to
expose.** A row says which party makes each promise, what checks it, and which test is seen failing first.

## 1 · What binds every row

- **No claim before its evidence.** No page, including `docs/positioning.md`, `rbac.md`, a feature page or a deck,
  states a row's result before the row meets its exit.
- **The verification policy applies whole.** Entry points are listed with the grep that found them before a fix (rule
  1). Tests are collected by discovery (rule 3). Each PR gets an independent adversarial review (rule 4). The feature page
  changes with the feature (rule 5): SR1 changes [http-gateway](../features/http-gateway.md), and SR3 changes
  [guarantee-report](../features/guarantee-report.md), [stem](../features/stem.md) and
  [hosted-components](../features/hosted-components.md), and its clocks-and-randomness row changes
  [`replay-nondeterminism-inventory.md`](../design/replay-nondeterminism-inventory.md).
- **Code is canon.** Each row cites the code it starts from. Where a document disagrees with the code, the code is read
  and the document fixed in the same PR.
- **Library, not platform.** No row adds a daemon or a control plane.

## 2 · The rows

<a id="sr1"></a>

### SR1 · Every gateway route closed unless declared public

**State (2026-12-18):** *closed on evidence* by #1038 (the builder, the layer, the library's routes), #1039
(`gw.extra_routes_auth` and the profiles) and #1042 (`mycelium-agentfacts`); the closure, promise by promise, is at the
end of this row, with what is *not built*. Behaviour change: `deprecations.md` §233. (Was *buildable*, decided
2026-12-18; built before CR6.)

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
3. **SR1 supplies the HTTP half of CR6's table.** The critique plan's CR6 and its decision D4
   ([`external-critique-2026-11-12.md`](external-critique-2026-11-12.md) §5) ask for a route table derived from the
   router, so that the C7 bypass matrix and `scripts/check-causal-doors.py` enumerate doors from it rather than from
   hand-kept lists. SR1's table covers the routes registered through the declared builder. Two things stay outside it.
   A router merged with `with_http_routes(Router)` is gated by default but cannot be enumerated. CR6 also covers doors
   that are not HTTP: a member's direct call, and the SDK serve stream. **SR1 is built first** (decided 2026-12-18);
   CR6 then builds on SR1's route table.

**Each surface it touches:**

- **Companions.** `mycelium-tuple-space`, `mycelium-blackboard`, `mycelium-wiki` and `mycelium-reason` mount only
  under `/gateway/`, and so does the wasm host's `/gateway/artifacts/publish`. None of them changes behaviour; whether
  their scopes move from `required_scope`'s table into their declarations is a later choice. `mycelium-agentfacts`
  declares its two `/.well-known/agent-facts*` paths public (`mycelium-agentfacts/src/http.rs`, the two `.public(...)`
  calls in `agent_facts_routes`, l. 52 and l. 57).
- **A2A.** `/.well-known/agent-card.json` and `/.well-known/agent.json` are declared public. `/a2a` is declared
  *admitted*: it is public at the bearer layer, and an evaluator decides admission (`a2a.admission`;
  `docs/operations/production-readiness.md`).
- **MCP.** `/mcp` is already gated (`mod.rs:549`) and does not change.
- **`/.well-known`** is never made a public prefix. Each path under it is declared one by one.
- **`/bulk/{corr_id}`** is a capability URL, declared public with that reason.
- **The CORS layer** (`mod.rs:577`) keeps answering a preflight before the gate.
- **A gateway with no credential model** (development) still answers every request; `gateway_auth` admits all there,
  and this row changes nothing about that case.
- **skillrunner's `/mgmt`** is **closed**: registered gated, not declared public (decided 2026-12-18). Its page is
  served only to a caller holding a bearer, as the gated routes it reads already are.

**Checkable promises and their tests** (planned, each seen failing first where it can fail). Scope checks exist only
under the `compliance` feature (`authz.rs:55`–`65`); without it, `gateway_auth` checks the bearer alone. So promise 4
runs under `--features compliance`, and the others in both the default lib run and the `compliance` run:

1. A route merged outside the gated prefixes and not declared public answers 401 without a bearer.
   `an_undeclared_merged_route_outside_the_gated_prefixes_answers_401`: this returns 200 today.
2. A route declared public answers without a bearer, and its handler runs.
   `a_route_declared_public_answers_without_a_bearer`.
3. The public surface equals the table's public set, and every other **registered** route answers 401 without a
   bearer. `every_registered_route_is_in_the_public_set_or_closed`, which enumerates the table, not a list. It replaces
   the listed-only half of today's test. A route merged with `with_http_routes(Router)` is not in the table, so the test
   cannot enumerate it. It is still closed, because the default-closed layer admits without a bearer only a
   `MatchedPath` in the declared public set, and an undeclared route can never be in that set. Promise 1's test checks
   that argument on one such route.
4. A merged route declared with scope S refuses a bearer without S with 403, naming S.
   `a_merged_route_requires_its_declared_scope`.

5. `gw.extra_routes_auth` is a guarantee with an id that resolves *enforced* once the default-closed layer is in place,
   and both secure profiles require it. `the_extra_routes_guarantee_reads_enforced_with_the_default_closed_layer`,
   seen failing first: today the class is DOC-ONLY and no id resolves.

**Decided 2026-12-18:**

- skillrunner's `/mgmt` is **closed**: gated, not declared public.
- `gw.extra_routes_auth` becomes a **guarantee with an id**, resolving *enforced* when the default-closed layer is in
  place rather than standing as a DOC-ONLY class, and it **joins the secure profiles** (`secure-single-domain` and
  `secure-multi-domain`, a revision bump) in the same MINOR. §233 covers it.
- **SR1 is built first.** CR6 builds on SR1's route table afterwards (item 3 above).

**Compatibility.** This is a behaviour change for any embedder that relied on an unlisted public route outside the
prefixes. §233 says how to declare such a route public, and what a mixed fleet sees (nothing: the change is per-node
HTTP only, with no wire change). It also covers the profiles' revision that requires `gw.extra_routes_auth`, and that
skillrunner's `/mgmt` now needs a bearer. It is a MINOR. The rbac.md public-surface paragraph is rewritten from "a review rule"
to the table.

**Does not:** decide authorisation beyond the bearer and scope layer (CR6's single door function is its own row); gate
anything on a gateway with no credential model; cover a reverse proxy in front of the node, which normalises paths its
own way (that is the operator's, stated in rbac.md).

**Size:** M. One PR for the builder, the layer and the library's routes. A second for the companions and the docs.

**Closure (2026-12-18, on evidence).** Each promise next to the code or test that delivers it:

- *"A request passes without a bearer only when its `MatchedPath` … is in the declared public set"*:
  `route_policy_gate` (`src/agent/http/mod.rs`); tests `an_undeclared_merged_route_outside_the_gated_prefixes_answers_401`,
  `a_route_declared_public_answers_without_a_bearer`, `a_merged_routers_fallback_is_gated` (`src/agent/http/http_tests.rs`).
- *"`/a2a` keeps `a2a_optional_auth`, and `/federation/*` keeps its federation credential"*: `A2A_ROUTES` and
  `FEDERATION_ROUTES` (`RoutePolicy::Admitted`), enumerated by `every_registered_route_is_in_the_public_set_or_closed`.
- *"A declared-routes builder offers `public(path, handler)`, `gated(path, scope, handler)`"*: `DeclaredRoutes::public`
  (with a reason) and `::gated`; refusals in `check_declaration`, tested by
  `a_public_wildcard_a_public_gated_family_and_a_second_declaration_are_refused`. *"and `admitted(path, evaluator-policy,
  handler)`"*: ***not built*** as a public method — only the library declares a route admitted (`declare_paths`).
  *"It yields both the axum `Router` and a route table"*: the table is public (`DeclaredRoutes::table()`); the router
  is ***not*** handed out — it is consumed only by `with_declared_routes` (`into_gated` is private), so a declaration
  cannot be mounted without its table.
- *"a route table of path, methods and policy"*: the table holds path and policy; ***not built:*** methods (a policy
  covers the path, whatever its methods; another router's method on a declared path is gated by its own table).
- *"`PUBLIC_PATHS` is derived from the table"*: `library_routes()`; `http::PUBLIC_PATHS` and `COMPANION_PUBLIC_PATHS`
  are gone.
- *"The declared public set is logged at start"*: the `info!(public = …, admitted = …)` line in `src/agent/http/mod.rs`
  (the router's assembly), read from the tables; no test of the log line itself.
- Promises 1–4: the four tests named under *Checkable promises*, all present in `http_tests.rs` (promise 4 under
  `--features compliance`). Promise 5: `the_extra_routes_guarantee_reads_enforced_with_the_default_closed_layer` and
  `the_secure_profiles_required_set_is_pinned` (`src/agent/guarantee.rs`, #1039).
- *"skillrunner's `/mgmt` is closed"*: delivered as **undeclared, hence gated** by the default-closed rule — merged with
  `with_http_routes` (`src/bin/skillrunner/main.rs`), not registered with `DeclaredRoutes::gated` as the decision
  worded it. No test hits `/mgmt` itself; promise 1's test covers the class (an undeclared merged route answers 401).
- *"`mycelium-agentfacts` declares its two `/.well-known/agent-facts*` paths public"*: `agent_facts_routes`
  (`mycelium-agentfacts/src/http.rs`); tests `on_a_credentialed_gateway_each_public_route_answers_without_a_bearer`,
  `every_route_is_declared_public_with_a_reason`. The release blocker that held it is removed.
- *"The rbac.md public-surface paragraph is rewritten … to the table"*: `docs/operations/rbac.md` (the public-surface
  paragraph names the table and its test).
- *"A gateway with no credential model … changes nothing"*, *"the CORS layer keeps answering a preflight before the
  gate"*: unchanged code paths, stated in §233; no test of their own in this row.

<a id="sr2"></a>

### SR2 · A property test: URL normalisation and authorisation agree

**State (2026-12-19):** *closed on evidence* by #1043 (the property, the fixed table and the regressions file);
the closure, promise by promise, with the gates enumerated and what is *not built*, is at the end of this row. No
behaviour change. (Was *buildable*, decided 2026-12-18 by the lead, under the maintainer's delegation of plan
decisions.)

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
3. A planted fault is seen failing first. Today the guard reads the same raw URI the router matched, so changing how
   the guard decodes, alone, makes the two diverge nowhere. The plant takes two parts:
   - a normalising layer in front of the router that rewrites the request URI (percent-decodes unreserved characters
     and collapses `//`), stashing the original path in a request extension;
   - the merged guard deciding on that stashed raw path rather than on the rewritten URI.

   With it, `/%67ateway/…` reaches a `/gateway/` route while the guard reads a path outside the prefix and lets it
   pass. **When the test is built, the plant must be confirmed to make it fail**, and the test must pass again once
   the plant is removed. The PR states both runs.

The property runs in both the default lib run and the `compliance` run, because scope checks exist only under
`compliance` (`authz.rs:55`–`65`). The wrong-scope bearer case is asserted only there.

**Does not:** test a reverse proxy's normalisation, which is out of process and the operator's; or change any decision.

**Size:** S–M, mostly the router extraction.

**Closure (2026-12-19, on evidence).** Built after SR1, which had already moved the router's assembly into
`build_gateway` (`src/agent/http/mod.rs`) and replaced the merged-router guard this row cites (`authz.rs:220`–`227`, a
prefix test on the raw `request.uri().path()`) with the default-closed layer. **The gates that decide on a path, at
closure**, found by `grep -rnE 'uri\(\)|\.path\(\)|MatchedPath|OriginalUri|RawPathParams' src mycelium-*/src` (tests
excluded) and `grep -rn 'from_fn\|route_layer\|\.layer(' src mycelium-*/src`:

| Gate | Decides on | In the property |
|---|---|---|
| `route_policy_gate` (`mod.rs`), on every declared router and the merged one | `MatchedPath`, looked up in the router's own table | yes |
| `gateway_auth` (`authz.rs`), on the `/gateway` nest and behind the gate above | `MatchedPath` → `required_scope`, or the declared scope; `alternative_scope(matched)` | yes |
| `companion_kind_gate` (`authz.rs`), inside `gateway_auth` | `MatchedPath` to pick the route; the kind from `RawPathParams` (percent-decoded, as the handler's `Path` reads it) | yes: a path parameter may be a companion's kind (`blackboard.b.post`), refused `403` for want of `board:read` on the kind routes, and its encoded spellings are compared |
| `cors_reads` (`cors.rs`), outermost when origins are named | the raw `req.uri().path()`, exact match against `CORS_READ_PATHS` | ***not built***: no origin is configured. A spelling that misses the list gets no CORS header and no answered preflight, and the read itself still passes `gateway_auth`, so it can only be stricter |
| `a2a_optional_auth`, `federation_auth` | headers only | `/a2a`, yes (an `a2a` build); `/federation/*`, ***not built*** (no edge attached) |

No gate reads the raw path to decide authorisation, and none was found to disagree with the router.

Each promise next to what delivers it (`src/agent/http/route_normalisation_tests.rs` unless named):

- *"Two request URLs that the router resolves to the same handler get the same authorisation decision … Resolving to
  no handler (404 or 405) is always allowed. Resolving to a handler under a weaker decision never is"*: `Fixture::check`,
  the oracle: the mutated request is unresolved (a 405, or a 404 with no matched route and no handler named) or has
  the canonical's matched route, handler and decision (401, 403, or let through); a handler reached under a weaker
  decision is reported as that.
- *"A proptest in the lib suite, `src/agent/http/route_normalisation_tests.rs`"*, *"It is not a fuzz target"*: the
  module is `#[cfg(test)]` under `src/agent/http/mod.rs`, so it runs in every lib run with `gateway`; 512 cases at a
  fixed seed (`RngSeed::Fixed`), about a quarter of a second.
- *"A failing case is kept in a checked-in regressions file"*: `proptest-regressions/agent/http/route_normalisation_tests.txt`,
  holding the two cases the first plant produced (one per build it was run in) and, since round 3, plant A's and plant B's three; they replay first on every run.
- *"The router assembly moves out of `run_http_server` into a function that returns the `Router`"*: SR1's
  `build_gateway` / `BuiltGateway`, used as they are; no seam was added.
- *"It drives the real axum router with the real auth layers, in process"*: `Fixture::build` hands `build_gateway` the
  routes a `GossipAgent` collected (`with_a2a`, `with_declared_routes`, `with_http_routes`). The one addition is a
  test-side `Router::layer`, outermost, stamping the `MatchedPath` on the response; no gate reads it.
- *"The test sends requests with `tower::ServiceExt::oneshot` … `tower`, with its `util` feature, is added as a
  dev-dependency if it is not already reachable"*: delivered as `tower_service::Service::{poll_ready, call}`, which is
  what `oneshot` does, through `tower-service`, already a `gateway` dependency; no dependency added.
- *"a credential model of two scoped tokens"*: under `compliance`, `HOLDER` (every scope the routes under test
  require, read from the declared tables and `required_scope`, no wildcard) and `LACKER` (`sr2:none`). Without
  `compliance` no scoped token exists, and the holder is the legacy token.
- *"a merged companion-shaped router that has one route under `/gateway/` and one declared public"*:
  `/gateway/companion/{item}` merged with `with_http_routes`, and `/companion/status` declared public, plus
  `/companion/report` declared gated; their handlers name themselves in a response header.
- *"The generator takes each route pattern … from SR1's table"*: `library_routes().table()`, `A2A_ROUTES` and the
  declared companion's table. The `/gateway` nest has no table: eight of its patterns are listed by hand (`NEST`, one
  per shape, `/gateway/signal/sse/{kind}` among them). ***Not built:*** every nest route, and the federation edge's
  route.
- *"It instantiates the pattern's parameters and applies one or more of the mutations above"*: `case()`, one to three
  `Mutation`s, one per listed form, plus `%5C` beside the raw backslash; letter case is applied to literal segments
  only (a parameter's value is case-sensitive by design, so upper-casing it names another value).
  Parameters are short names or a companion's kind (on a kind route, every parameter is the kind in half the cases).
  Two generated forms aim at a parameter: an unreserved character percent-encoded inside it, and an *escape*, its
  value replaced with `..%2F` (or `../`) to the root and a public probe, or for a wildcard the climb appended
  (`p0/../../health`). The router keeps the gated route, with the parameter holding `../`, so the decision must stay
  the gated one; a companion's kind is never replaced, only appended to, since another kind is another value. The
  `http` crate accepts a raw backslash in
  a path, so those forms reach the router; a target it refuses to parse would be counted unresolved, as hyper
  refuses it before any router.
- *"Each request is sent three times … The wrong-scope bearer case is asserted only there"*: `Fixture::bearers`.
- Promise 1, `normalised_and_canonical_urls_get_the_same_decision`; promise 2,
  `a_fixed_table_of_known_confusions_is_unresolved_or_equal` (every form at every position on every route, each kind
  route also with a companion's kind, upper- and lower-case hex, and every escape: 1343 forms in a default build, 1488
  under `compliance,a2a`; plus the listed forms spelled out, encoded and double-encoded dot segments and separators and
  four escapes from a gated parameter or wildcard to `/health` among them, each failure naming its form). Both tests first check the oracle is not blind: every canonical form's stamp
  names its own pattern.
- Promise 3, *"A planted fault is seen failing first"*: the plant (not committed) wrapped the assembled router in a
  normalising layer that percent-decoded unreserved characters and collapsed `//`, stashing the raw path in an
  extension, and made `route_policy_gate`'s undeclared arm pass a request whose stashed raw path was outside
  `/gateway/`, `/federation/` and `/a2a`, as the pre-SR1 guard did. With it, both tests failed in the default build
  and in `--features compliance,a2a`: the property's shrunk case was `/%67ateway/companion/a`, 401 canonical and 200
  mutated with the companion's handler, no bearer; the table listed 13 forms (`%67ateway` … `gatewa%79`, `//gateway`).
  With the plant removed, both pass in the default, `compliance,a2a` and `tls,metrics,a2a,llm` builds. Since the
  review's blind-oracle guard, the same plant fails both tests earlier, as *"the oracle is blind"*: its wrapper hides
  `MatchedPath` from the stamp.
  The review's round 3 added two plants, each seen failing both tests on the bypass itself, then removed (snapshot
  copied back, `touch`ed) and passing:
  - *Plant B*, the default-closed layer resolving the raw path (percent-decode, dot segments) and admitting a request
    that resolves to a public probe: in the default build the property shrank to `GET /signals/..%2F..%2F..%2Fhealth`
    (no bearer: 401 canonical, 200 mutated, route `/signals/{kind}`) and the table listed 44 of 1343 forms; under
    `compliance,a2a` the property shrank to `GET /consensus/../../../health` (route `/consensus/{*slot}`) and the
    table listed 44 of 1488.
  - *Plant A*, `companion_kind_gate` reading the raw, undecoded kind (`compliance,a2a`): the property shrank to `GET
    /gateway/mailbox/%62lackboard.b.post` (holder: 403 canonical, 200 mutated) and the table listed 67 of 1488.
  Their shrunk cases joined the regressions file.
- *"Does not: test a reverse proxy's normalisation"*: not tested.

<a id="sr3"></a>

### SR3 · The wasm host's confinement in the production profiles

**State (2026-12-19):** *closed on evidence* by #1044 (the `host.*` ids), #1046 (the ambient probe), #1045 (the
`[hosts]` memory cap), #1047 (the stem's attachment, the activation ids in the core, `Provisioner::new` fallible) and
#1048 (`secure-single-domain` rev 7 and `secure-multi-domain` rev 3 require the five ids); the closure, promise by
promise, is at the end of this row, with what is *not built*. Behaviour change: `deprecations.md` §234. (Was
*buildable*, decided 2026-12-18.)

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
| Duration | a 5 s wall-clock deadline on every call and on start-up, always on in the stem (`call_deadline_ms = 0` refused). The library can pass `with_call_deadline(None)`. Epoch checks run in guest code only, so a blocking host import is not interrupted | `host.rs:163`, `:436`, `:538`–`543`; `stem.rs:790`; `capability_config.rs:1458`; tests `:861`, `:885`. **No upper cap**: only `0` is refused, and a deadline too large to count in ticks means no deadline (`host.rs:176`–`184`) |
| CPU share, concurrency | **weak**: each call runs on a `spawn_blocking` thread (`runtime.rs:502`), with one instance per install. The only bound across installs is tokio's blocking pool, 512 threads by default, which is a ceiling on threads, not a CPU share | — |
| KV write and emit volume | **not found** beyond the per-call fuel and deadline | — |
| Revocation during execution | **not built, by decision**: a revocation refuses new installs and does not stop a running one (critique plan CR7, §5 D9). After a withdraw, an in-flight call finishes on its thread, bounded by the deadline, and its instance is not replaced | `runtime.rs:321`–`324` |

**Can the node report it?** `guarantee.rs` cannot see the host: `mycelium-wasm-host` depends on `mycelium`, not the
reverse. The host already reports through `GossipAgent::register_guarantee` (`src/agent/mod.rs:2895`), which is the
precedent. But a profile that requires a registered id **refuses every node that did not register it**: "a requirement
does not vanish with its registrar": `check` puts every required id the report lacks in `unknown` (`guarantee.rs:417`; the message at `:398`). Adding `stem.*` ids to the two profiles as they stand
would refuse every embedded node and every `mycelium` binary that hosts no components.

**The recommendation.** The node promises about itself, and the host is part of the node's process, so the node reports
it, in the five-state vocabulary:

1. **Core-declared ids, resolved from what the host attaches before `start()`.** The ids are declared in
   `guarantee.rs`, so a profile can require them. A core attachment carries a plain-data summary of the host's policy:
   per-publisher-class fuel, the deadline, the memory and table caps, the threads setting, the WASI grants and the
   provenance policy (trusted publishers, `accept_unsigned`, trusted reviewers), and the declared `[hosts].kinds`.
   **The stem binary attaches it from its
   `[hosts]` table before `agent.start()`**, following the precedent of `confinement_guarantee(&units)`
   (`mycelium-wasm-host/src/bin/mycelium-stem.rs:196`; `start()` at `:199`). It cannot be done in `Provisioner::new`:
   the stem builds the provisioner after `start()` (`stem.rs:431`), a registration after the boundary is refused
   (`register_guarantee`, `src/agent/mod.rs:2893`), and the trusted publishers and fuel are set on the provisioner after
   it is built. `[hosts]` is read before start and is the same table the provisioner is configured from later, so the
   report and the behaviour read one source.
   - **An attachment after `start()` is refused by name**, as `register_guarantee` is. A node that never attaches reads
     *not_applicable*.
   - An embedder that builds a `Provisioner` on a started node without attaching: when the selected profile requires
     the host ids, `Provisioner::new` **refuses**, naming the missing attachment (decided 2026-12-18). It returns
     `Self` today (`mycelium-wasm-host/src/provisioner.rs:384`), so the refusal needs a fallible constructor, a source
     break §234 names, or a provisioner that installs nothing and says why; the PR states which. Under any other
     profile, or none, it warns and counts that case (a late-attachment counter, as `note_attachment` does), the node
     is reported *not_applicable* while it hosts, and the row states that as a limit.
2. **The ids** (decided 2026-12-18):
   - `host.component_bounded`: memory, table and deadline on, with the deadline **at or below 60 s**; fuel set for
     every non-operator publisher. Today only `0` is refused, so a very large `call_deadline_ms` would read as bounded
     while meaning no deadline. **The memory cap is the operator's, in `[hosts]`**: a new setting that `[hosts]`
     validates and the provisioner passes to `with_memory_limit` (`host.rs:270`), defaulting to the host's current limit,
     `DEFAULT_MEMORY_LIMIT_BYTES` = 256 MiB (`mycelium-wasm-host/src/host.rs:101`); the decision sets no new number.
     `[hosts]` validation refuses `0` and any value above 4 GiB, the wasm32 address space, so a huge setting cannot
     read *enforced* while meaning no limit (the lead's decision of 2026-12-18, under the maintainer's delegation; no
     new default). For a **wasm instance**, an entry's signed `mem_bytes` is a **request, honoured only downward**: the
     instance's limit is the lesser of the request and the cap. `mem_bytes = 0` means *not declared* (the provisioner's
     guards, `mycelium-wasm-host/src/provisioner.rs:751`, `:755`; the shipped descriptors at
     `object_store_source.rs:435`, `:469`), so the operator's cap applies. An entry whose `mem_bytes` exceeds the cap is
     **refused at election**, as the provisioner already refuses one that exceeds the memory headroom (`Err("memory")`,
     `provisioner.rs:751`–`765`), and is not installed to run with less memory than its signed requirement. The rule
     is the wasm runtime's: `mem_bytes` is shared with blob and model entries, whose memory this cap does not set.
   - `host.component_no_ambient`: no filesystem, environment, network or subprocess, with the clocks and randomness grant
     **stated in the promise, not narrowed**: a guest reads the wall and monotonic clocks and the secure random source.
     Making a guest's time and entropy replay belongs with the sim work, not this row.
   - `host.install_signed`: `trusted_publishers` non-empty, not `accept_unsigned` (from SR4).
   - The two existing `stem.activation_*` ids, moved to the same core-declared form in the same change, and required by
     the profiles' revision. **This is a migration.** `register_guarantee` refuses a core id (`guarantee.rs:505`–`511`, tested at `:1612`), so
     the stem must stop registering them at `mycelium-stem.rs:196`–`198` in the same change. §234 covers it.

   **A stem whose `[hosts].kinds` omits the wasm kind** runs no wasm component: `stem.rs:441`–`446` removes the
   runtime `Provisioner::new` registered unless the kind is declared. So `host.component_bounded` and
   `host.component_no_ambient` read *not_applicable* without the wasm kind, from the kinds the summary carries.
   `host.install_signed` still applies to any `[hosts]`, because a blob install is decided by the same publisher trust.
3. **The five states:**
   - *enforced*: a host is attached and each condition holds.
   - *not_configured*: a host is attached and a condition fails, naming the setting. Examples: `fuel_per_call` absent
     while non-operator publishers are trusted, `accept_unsigned` set, or the deadline off or above the cap.
   - *not_applicable*: no capability host is attached. That covers an embedded node, the `mycelium` binary, and a
     stem with no `[hosts]` table, which attaches nothing. The component ids also read *not_applicable* when `[hosts]`
     declares no wasm kind (above). The two core-declared `stem.activation_*` ids read *not_applicable* on any node that
     attaches no activation policy, such as an embedded node or the `mycelium` binary; otherwise the profiles'
     revision would refuse every node that is not a stem.
   - *not_in_build*: unused, because a build without the host hosts nothing, and *not_applicable* says so truthfully.
   - *not_verifiable_here*: an `ExternalPrerequisite`, `host.os_bounded`, for what only the OS can bound: CPU share and
     the process's memory (cgroup or ulimit).
4. **The profiles.** A revision bump of both profiles requires these ids: the three `host.*` ids and the two
   `stem.activation_*` ids. A stem under `secure-single-domain` without `fuel_per_call` is then refused at start,
   naming the setting. G12 allows a MINOR to add a requirement met by
   configuration; §234 is the upgrade note.

**Checkable promises and their tests** (planned):

- `a_guest_opening_a_file_or_socket_or_reading_env_gets_nothing`. It needs a new fixture component,
  `ambient-probe-component`, beside `mycelium-wasm-host/tests/fixtures/echo-component`. Its `handle` tries to open `/`
  and a file, read the environment, and connect a TCP socket to a loopback port, and it reports each result. This pins
  the WASI defaults, which are unpinned today. **Plant:** give `host.rs:249`'s builder `.inherit_env()` and a preopened
  directory (`.preopened_dir(…)`), and for the socket, an allowing `socket_addr_check` or `.inherit_network()`. The
  test must fail on each plant, and pass again once the plant is removed.
- `the_clocks_and_randomness_grant_is_as_stated`: the same fixture reads the wall clock and draws random bytes. The test
  asserts that both are granted, as the promise states (decided 2026-12-18: stated, not narrowed), so a later narrowing
  or widening changes a pinned test in the open.
- `a_node_with_no_capability_host_reads_not_applicable`.
- `a_stem_without_agent_fuel_is_refused_under_secure_single_domain`: it runs the stem's start path with a `[hosts]`
  that trusts a non-operator publisher and sets no `fuel_per_call`.
  - Its baseline stem provides every other requirement. A **control run** shows that it starts under today's profile,
    following the every-requirement fixture `a_node_providing_every_requirement_starts_under_the_secure_profile`
    (`src/lib_tests.rs:19379`). So the test's failure on today's code is the missing refusal, not a setup gap.
  - It fails first against today's profile, which admits that stem. It still fails under the attach-before-start design
    until the profile's revision requires the ids.
  - The refusal must name both the id and `hosts.fuel_per_call`.
- `the_guarantee_and_the_hosts_behaviour_read_one_policy`: a change of the attached policy moves both, as ER36's
  review required of `stem.activation_confined` (`activation_sandbox.rs:1132`).
- `a_host_policy_attached_after_start_is_refused_by_name`.
- `a_deadline_above_60s_reads_not_configured`: `call_deadline_ms` of 60 001 reads *not_configured* naming the setting;
  60 000 reads *enforced*.
- `the_operator_memory_cap_bounds_an_instance_and_a_signed_request_only_lowers_it`: a `[hosts]` cap below 256 MiB bounds
  an instance's growth; a wasm entry whose signed `mem_bytes` is below the cap gets its request as its limit, one with
  `mem_bytes = 0` gets the cap, and one above the cap is refused at election. `[hosts]` with a cap of `0` or above
  4 GiB is refused by validation. Seen failing first: today the instance limit is fixed at 256 MiB, and `mem_bytes`
  is read only for the election's headroom check and the in-flight reservation (`provisioner.rs:627`, `:751`–`765`),
  never as the instance's limit.
- `a_node_without_a_stem_reads_the_activation_ids_not_applicable`: an embedded node and the `mycelium` binary's start
  path, under the profiles' new revision, read both `stem.activation_*` ids *not_applicable* and start.
- `the_activation_ids_are_core_declared_and_the_stem_no_longer_registers_them`: the profiles require both
  `stem.activation_*` ids, and the stem's start path registers neither (a registration of a core id is refused).
- `a_late_provisioner_is_refused_under_a_profile_requiring_the_host_ids`: `Provisioner::new` on a started node with no
  attached policy, under `secure-single-domain`'s new revision, is refused by name; the same call under no profile
  warns and bumps the late-attachment counter (`a_late_provisioner_without_a_requiring_profile_is_warned_and_counted`).
- `a_stem_attaches_its_host_policy_from_hosts_before_start`: the stem binary's start path, with the report read
  before the first install.

**Does not:** stop a running guest on revocation (D9 stands); bound CPU share in-process; narrow the clocks and
randomness grant for replay (the sim work's); cover a `WasmHost` an embedder builds and drives without a `Provisioner`
and without attaching a policy, which stays invisible to the report (*not_applicable*) and is stated as such. A late
`Provisioner::new` is refused only under a profile that requires the host ids; under any other it stays warned,
counted and *not_applicable*, stated as a limit.

**Decided 2026-12-18:**

- **The ids:** `host.component_bounded`, `host.component_no_ambient` and `host.install_signed`. The two
  `stem.activation_*` ids move to the core-declared form in the same change (the migration §234 covers), and the
  profiles' revision requires them.
- **The deadline cap is 60 s.**
- **Memory is configurable by the operator in `[hosts]`.** The signed `mem_bytes` is a request, honoured only downward
  for a wasm instance. (Refusing an entry above the cap at election, and the cap's bound, above 0 and at most 4 GiB,
  are the lead's, under the maintainer's delegation.)
- **The clocks and randomness grant is stated in the promise, not narrowed** now. Replay belongs with the sim work.
- **A late `Provisioner::new`** (on a started node with no attached policy) **is refused when the selected profile
  requires the host ids.** Otherwise it is warned and counted as before.

**Size:** M.

**Closure (2026-12-19, on evidence).** Built in four PRs and this row's last: #1044 (the `host.*` ids and
`attach_host_policy`), #1046 (the ambient probe, test-only), #1045 (the `[hosts]` memory cap), #1047 (the stem's
attachment, the activation ids in the core, `Provisioner::new` fallible) and #1048 (the profiles' revision). Each
promise next to the code or test that delivers it; line numbers are at #1048's head.

*The four points:*

- *"Core-declared ids, resolved from what the host attaches before `start()` … a plain-data summary of the host's
  policy: per-publisher-class fuel, the deadline, the memory and table caps, the threads setting, the WASI grants and
  the provenance policy (trusted publishers, `accept_unsigned`, trusted reviewers), and the declared `[hosts].kinds`"*:
  `HostPolicy` and `WasiGrants` (`src/agent/host_policy.rs:86`, `:54`); the descriptors (`src/agent/guarantee.rs:1363`–
  `:1410`); `the_host_ids_are_core_declared` (`host_policy.rs:607`) (#1044).
- *"The stem binary attaches it from its `[hosts]` table before `agent.start()`"*: `attach_before_start`
  (`mycelium-wasm-host/src/stem.rs:839`), called at `mycelium-wasm-host/src/bin/mycelium-stem.rs:210`, before `start()`
  at `:211`; the policy is read from the host `wasm_host_for` (`stem.rs:811`) builds, so *"the report and the behaviour
  read one source"*: `the_guarantee_and_the_hosts_behaviour_read_one_policy` (`stem.rs:2206`), and `Stem::start`
  refuses a unit whose `[hosts]` differs from the attached policy (`stem.rs:347`;
  `a_stem_whose_hosts_differ_from_the_attached_policy_is_refused`, `stem.rs:2332`) (#1047); likewise a unit whose
  `[[activation]]`s differ from the ones the attached assessor was built from (`ActivationAssessor::describing`,
  `Stem::start`; `a_stem_whose_activations_differ_from_the_attached_assessor_is_refused`, both directions, #1048's
  review M1).
- *"An attachment after `start()` is refused by name, as `register_guarantee` is. A node that never attaches reads
  not_applicable"*: `attach_host_policy` (`host_policy.rs:393`) against `start()`'s seal (`src/agent/lifecycle.rs:517`);
  `a_host_policy_attached_after_start_is_refused_by_name` (`host_policy.rs:725`),
  `an_attachment_after_a_refused_start_is_refused_and_counted`, `a_node_with_no_capability_host_reads_not_applicable`
  (`host_policy.rs:595`) (#1044).
- *"`Provisioner::new` refuses, naming the missing attachment … the PR states which"*: the fallible constructor
  (`mycelium-wasm-host/src/provisioner.rs:414`, `deprecations.md` §234) (#1047); refused under a shipped profile since
  #1048: `a_late_provisioner_is_refused_under_a_profile_requiring_the_host_ids`
  (`mycelium-wasm-host/src/secure_profile_tests.rs:141`). *"Under any other profile, or none, it warns and counts …
  stated as a limit"*: `require_host_policy` (`host_policy.rs:516`);
  `a_late_provisioner_without_a_requiring_profile_is_warned_and_counted` (`provisioner.rs:2161`); the limit is in
  *Does not* and on [hosted-components](../features/hosted-components.md).
- *"`host.component_bounded`: memory, table and deadline on, with the deadline at or below 60 s; fuel set for every
  non-operator publisher"*: `component_bounded` (`host_policy.rs:289`); `the_component_bound_names_the_setting_it_misses`
  (`:655`), `a_deadline_above_60s_reads_not_configured` (`:642`) (#1044). *"The memory cap is the operator's, in
  `[hosts]` … `[hosts]` validation refuses `0` and any value above 4 GiB"*: `HostsDecl::memory_limit_bytes` and its check
  (`src/capability_config.rs:1246`, `:1478`), `WasmHost::with_memory_cap` (`mycelium-wasm-host/src/host.rs:453`);
  `the_loader_refuses_by_name` (`capability_config.rs:2344`), `hosts_memory_limit_bytes_reaches_the_stems_wasm_host`
  (`stem.rs:926`) (#1045). *"`mem_bytes` is a request, honoured only downward … refused at election"*:
  `instance_memory_limit` (`host.rs:466`), the `memory_cap` refusal in `eligibility` (`provisioner.rs:808`–`:816`);
  `the_operator_memory_cap_bounds_an_instance_and_a_signed_request_only_lowers_it` (`provisioner.rs:2322`),
  `a_signed_request_only_lowers_the_instance_memory_limit` (`host.rs:1106`) (#1045).
- *"`host.component_no_ambient` … with the clocks and randomness grant stated in the promise, not narrowed"*:
  `component_no_ambient` (`host_policy.rs:312`), the promise text (`guarantee.rs:1374`);
  `the_no_ambient_promise_names_each_grant` (`host_policy.rs:680`) (#1044).
- *"`host.install_signed`: `trusted_publishers` non-empty, not `accept_unsigned`"*: `install_signed`
  (`host_policy.rs:328`); `install_signed_names_the_provenance_setting` (`:701`) (#1044).
- *"The two existing `stem.activation_*` ids, moved to the same core-declared form … the stem must stop registering
  them"*: the descriptors (`guarantee.rs:1399`, `:1405`), resolved from the assessor `attach_activation_assessor` attaches
  (`host_policy.rs:417`); `the_activation_ids_are_core_declared_and_the_stem_no_longer_registers_them` (`stem.rs:2246`)
  (#1047). *"and required by the profiles' revision"*: #1048, below.
- *"A stem whose `[hosts].kinds` omits the wasm kind … `host.component_bounded` and `host.component_no_ambient` read
  not_applicable … `host.install_signed` still applies to any `[hosts]`"*:
  `a_host_without_the_wasm_kind_reads_the_component_ids_not_applicable` (`host_policy.rs:712`) (#1044), and the
  provisioner runs only the policy's kinds (the blob-only half of `the_guarantee_and_the_hosts_behaviour_read_one_policy`)
  (#1047).
- *The five states*: *enforced* and *not_configured*, the tests above; *not_applicable* for an embedded node, the
  `mycelium` binary and a stem with no `[hosts]` — `a_node_with_no_capability_host_reads_not_applicable` (#1044),
  `a_node_without_a_stem_reads_the_activation_ids_not_applicable` (`src/agent/declared_authority_tests.rs:427`, an
  embedded node and the binary's start path, under both profiles) and the no-`[hosts]` control run of
  `a_stem_without_agent_fuel_is_refused_under_secure_single_domain` (#1048); *not_in_build*: unused, as planned (no
  `host.*` resolution returns it); *not_verifiable_here*: `host.os_bounded`,
  `a_bounded_host_reads_enforced_and_the_os_bound_unresolved` (`host_policy.rs:630`) (#1044).
- *"The profiles. A revision bump of both profiles requires these ids: the three `host.*` ids and the two
  `stem.activation_*` ids"*: `SECURE_SINGLE_DOMAIN` rev 7 (`guarantee.rs:298`, the five ids to `:325`) and
  `SECURE_MULTI_DOMAIN` rev 3 (`:349`, to `:376`); `the_secure_profiles_required_set_is_pinned`,
  `the_multi_domain_profile_is_the_single_domain_set_and_the_family` (#1048). `host.os_bounded` is not required: an
  external prerequisite in a profile reads unmet on every node that hosts (`check`, `guarantee.rs`; the pinned test asserts it is
  absent), so it is listed unresolved on a node that hosts, as `net.confinement` and `clock.sync` are. *"A stem under
  `secure-single-domain` without `fuel_per_call` is then refused at start, naming the setting"*:
  `a_stem_without_agent_fuel_is_refused_under_secure_single_domain` (`secure_profile_tests.rs:98`) (#1048).
  *"§234 is the upgrade note"*: `deprecations.md` §234, "The profiles require the host's confinement" (#1048).

*The checkable promises:*

- `a_guest_opening_a_file_or_socket_or_reading_env_gets_nothing` (`mycelium-wasm-host/tests/ambient.rs:75`) over the
  `ambient-probe-component` fixture, seen failing on each plant the row names (`.inherit_env()`, a preopened directory,
  `.inherit_network().allow_tcp(true)`, an allowing address check, UDP, name lookup) and passing once each was removed
  (#1046). The network has two locks in wasmtime-wasi 51 — the address check and `allow_tcp` / `allow_udp` — so the plant
  needed both; stdio stays the dependency's default and is not pinned (said on
  [hosted-components](../features/hosted-components.md)).
- `the_clocks_and_randomness_grant_is_as_stated` (`ambient.rs:115`) (#1046); the grant is a row of
  [`replay-nondeterminism-inventory.md`](../design/replay-nondeterminism-inventory.md) §2.4 (#1048, the §1 promise).
- `a_node_with_no_capability_host_reads_not_applicable` (`host_policy.rs:595`) (#1044).
- `a_stem_without_agent_fuel_is_refused_under_secure_single_domain` (`secure_profile_tests.rs:98`) (#1048): the stem's
  start path (`attach_before_start`, then `start()`) on a node configured from a file, as `mycelium-stem -c` loads one,
  providing every other requirement; the refusal names `profile \`secure-single-domain\` rev 7`,
  `host.component_bounded` and `hosts.fuel_per_call`. **Control runs:** the same stem with `fuel_per_call` starts, every
  `host.*` id enforced; a stem with no `[hosts]` starts. **Fail-first:** on `main` at `64a114f2` (rev 6, with #1047's
  attach-before-start in place) the stem without fuel *started* — today's profile admitted it — and the test failed at
  its `expect_err`, after both control runs had passed.
- `the_guarantee_and_the_hosts_behaviour_read_one_policy` (`stem.rs:2206`) (#1047).
- `a_host_policy_attached_after_start_is_refused_by_name` (`host_policy.rs:725`) (#1044).
- `a_deadline_above_60s_reads_not_configured` (`host_policy.rs:642`) (#1044).
- `the_operator_memory_cap_bounds_an_instance_and_a_signed_request_only_lowers_it` (`provisioner.rs:2322`) (#1045).
- `a_node_without_a_stem_reads_the_activation_ids_not_applicable` (`declared_authority_tests.rs:427`) (#1048): an
  embedded node and the `mycelium` binary's start path (`GossipConfig::load_from_file`, then `GossipAgent::new` and
  `start()`, as `main.rs`'s `run`; in-process — the built binary is not spawned), under `secure-single-domain` rev 7 and
  `secure-multi-domain` rev 3, read the five ids `not_applicable` and start; `mycelium doctor` over the same file says
  it would start. Failed first on `64a114f2`: neither profile required the ids.
- `the_activation_ids_are_core_declared_and_the_stem_no_longer_registers_them` (`stem.rs:2246`) (#1047).
- `a_late_provisioner_is_refused_under_a_profile_requiring_the_host_ids` (`secure_profile_tests.rs:141`) (#1048): failed
  first on `64a114f2` (the provisioner was admitted, warned and counted); and
  `a_late_provisioner_without_a_requiring_profile_is_warned_and_counted` (`provisioner.rs:2161`) (#1047).
- `a_stem_attaches_its_host_policy_from_hosts_before_start` (`stem.rs:2179`), with the report read before the first
  install (#1047); `the_stem_doctor_reads_what_the_stems_start_would` (`stem.rs:2277`) shows `mycelium-stem --doctor`
  runs the same attachment.

*Decided 2026-12-18:* the ids — the five, above; *"the deadline cap is 60 s"* — `HOST_CALL_DEADLINE_CAP_MS`
(`host_policy.rs:37`); *"memory is configurable by the operator in `[hosts]` … honoured only downward … refusing an
entry above the cap at election, and the cap's bound, above 0 and at most 4 GiB"* — #1045, above; *"the clocks and
randomness grant is stated in the promise, not narrowed"* — the promise text and `the_clocks_and_randomness_grant_is_as_stated`;
*"a late `Provisioner::new` … is refused when the selected profile requires the host ids. Otherwise it is warned and
counted"* — the two late-provisioner tests.

***Not built*** (each stated, none a promise of this row): stopping a running guest on revocation (D9 stands); a CPU
share bounded in-process (`host.os_bounded` is the OS's, listed unresolved); a guest's clocks and entropy replaying
(the sim work's); a `WasmHost` an embedder drives without a `Provisioner` and without attaching a policy, which the
report does not see (*not_applicable*); a late `Provisioner::new` outside the two production profiles, warned, counted
and *not_applicable*; a blocking host import interrupted by the deadline (it is checked in guest code, said in
`host.component_bounded`'s promise); a Linux backend that limits an activation's connection by address (for example a network namespace with the proxy on a Unix socket); until then a Linux stem under the production profiles cannot use egress (decided at #1048's review: kept, since without `connect` seccomp
refuses every socket, so what passes on Linux is strictly more confined). **A behaviour this row adds that the plan did not name:** on Linux, an activation
with `[activation.confine.egress]` reads `stem.activation_egress` *not_configured* (Landlock bounds a port, not an
address), so a Linux stem running one is refused under both profiles; §234 says so.

<a id="sr4"></a>

### SR4 · An audit of capability installation against five decisions

**State (2026-12-19):** *closed on evidence* by #1049: the audit's table below, with ten characterisation tests and no
behaviour change (review round 1 added an entry point, the MCP bridge's takeover and two rows). Its gaps went to six
proposed rows, **SR5–SR10**, and to rows that already hold them (CR7 items 1–4, D9, CR4). SR5–SR10 were
*proposed*, *buildable* since the decisions of 2026-12-19 (rev 0.5; each row's *Decided* paragraph), and are all
*closed on evidence* (SR5 last, 2026-12-20). (Was *buildable, as an audit*.)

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

- `mycelium-wasm-host/src/catalog.rs`: the entry, its signed message, `verify_provenance`, and the reviewer
  acceptance (`verify_acceptance`, `is_loadable`).
- `provisioner.rs`: `require_provenance`, `provenance_ok`, `eligibility`, `provision_round` and the demand and presence
  passes.
- `stem.rs`: staging and the tick.
- `runtime.rs` and `artifact.rs`: verification before instantiation and placement.
- `activation.rs`.
- `gateway.rs`: `POST /gateway/artifacts/publish` under `artifact:publish` (`src/agent/http/authz.rs:515`).
- `src/capability_config.rs`: `[hosts]` and its `validate()`.
- `src/agent/demand.rs`: `req/`.
- The provider-side check for a hosted component's kind: `provider_enforcement::check` and `protected_here`.
- `src/agent/capability_handle.rs`: the reserved namespaces at advertise.

**Output.** One table, decision → code → test → gap. Each code cell is a `file:line` and each test cell is a test name
or *none*. Each gap is written as a proposed row with its promise and its fail-first test. The table goes in this
section, and a `.log` entry records the pass.

**First pass** (a light read on 2026-12-17, kept as the record; **the audit's table below supersedes it**, and its line
numbers are from `86b679a8`):

| Decision | Checked where | Test | Known gap |
|---|---|---|---|
| Integrity | `verify_artifact` (`artifact.rs:129`) before instantiation and placement (`runtime.rs:689`, `:1055`) | `provision_fetches_and_verifies_before_instantiating` (`host.rs:703`) | Bytes are **staged before provenance is checked**: the stem stages every entry of a declared kind (`stem.rs:533`–`545`), which is CR7 item 1, planned |
| Authenticity | `verify_provenance` (`catalog.rs:187`) over kind, artifact, requirements and `provides`; `provenance_ok` on both the demand pass (`provisioner.rs:1295`) and the presence pass (`:1435`); the stem refuses an empty `trusted_publishers` unless `accept_unsigned` (`capability_config.rs:1603`) | `require_provenance_refuses_unsigned_but_installs_trusted_signed` (`provisioner.rs:2510`) | The library `Provisioner` with no keys installs anything (`provisioner.rs:675`), which is CR7 item 4, decided (D13). `size_bytes` sits outside the signature and sets the budget and the ranking (owner-signed inventory, `installable/…`), which is CR7 items 1 and 2 |
| Authorisation (namespace) | **not found in a first read.** Any trusted publisher may sign for any `(namespace, name)`. Two namespaces are closed to every publisher, not bound to one: an `llm-meta/…` entry is refused at eligibility (`provisioner.rs:716`), and a `schedule/…` install is refused when it advertises (`reserved_capability_namespace`, `src/agent/capability_handle.rs:99`; `src/capability.rs:508`). The operator and agent split (`operator_publishers`) sets fuel only (D19) | — | **New**: no publisher-to-namespace binding. This is the likeliest new row. **An interaction with CR7:** CR7's rollback sequence is kept per publisher and name, so it does not bind a *second* trusted publisher. Another trusted key can publish a line for the same `(ns, name)` whose sequence nothing compares, and its line competes with the first. The namespace row should bind the two |
| Reviewer acceptance (D20) | a proposed entry loads for real only once a listed reviewer's acceptance verifies over the publisher's signature (`verify_acceptance`, `is_loadable`, `catalog.rs:230`–`244`); otherwise it runs only in the shadow lane, which takes no demand. The stem sets the reviewers from `[hosts].trusted_reviewers` (`stem.rs:503`) | `provisioner.rs:2896`, `:2992` (tests using `require_reviewers`) | To be read by the audit: whether the shadow lane's execution is bounded and confined as a live install's is |
| Confinement | SR3's table | SR3's | SR3 |
| Lifecycle | **not found**: the signed message has no sequence, expiry or revocation (`catalog.rs:154`–`168`), and withdrawal is a tombstone | — | CR7 item 3, planned. A revocation does not stop a running install (D9). Whether a restart re-decides a placed install against a changed trust list is **inferred** (each round re-runs `provenance_ok`), not verified |
| Demand never confers authority | the demand pass requires provenance and eligibility before it installs (`provisioner.rs:1295`). Demand (`req/`) is unsigned, and a forged one installs a catalogued entry, bounded by provenance (owner-signed inventory, `req/…`) | — | Holds only while `trusted_publishers` is non-empty. Under `accept_unsigned`, demand plus any gossiped line installs, which is said at start but not refused under a profile (SR3's `host.install_signed`) |
| Install separate from execute | **built at an enforcing provider.** Install is decided by publisher trust plus `[hosts]`. Execution is decided separately: `protected_here` treats every `cap.invoke/{ns}/{name}` kind (`HOSTED_CAPABILITY_KIND_PREFIX`) as protected work (`src/agent/provider_enforcement.rs:1016`), decided with the resource read from the kind (`:1122`) and the door named `hosted_capability` (`:503`), reached through `rpc_rx` (`src/agent/rpc.rs:292`). A `tool/{name}` install's MCP bridge is decided once, as the client, and hands the admitted call over an in-process channel (`mycelium-wasm-host/src/runtime.rs:555`–`562`). `deprecations.md` §108; [hosted-components](../features/hosted-components.md) lines 64–69 | `src/agent/hosted_capability_door_tests.rs`; `mycelium-wasm-host/tests/hosted_capability_enforcement.rs:171`, `:213`, `:219` | The limit: with provider enforcement off, and no cohort budget, a member's direct call is not decided. `prov.enforcement` is required by both production profiles, so a node under either is not in that case |

**The audit (2026-12-19, on `main` at `1d4ac02b`, after SR3).** Line numbers are at that commit; a test cell's line is
in this PR's tree.

*The entry points, enumerated before concluding* (verification policy rule 1). Every place that installs, chooses,
verifies, stages, publishes or executes a catalogued artifact:

| Entry point | Where | Found by |
|---|---|---|
| The demand pass | `provision_round`, demand-driven loop, `mycelium-wasm-host/src/provisioner.rs:1386`–`1505` | `grep -n "try_start_install_as(" mycelium-wasm-host/src/provisioner.rs` (three callers: `:1469`, `:1500`, `:1626`) |
| The presence pass | the same, `:1509`–`1631` | the same grep |
| The shadow lane | the demand pass's unloadable branch, `:1447`–`1476`, installing under `shadow_name` (`:1044`–`1046`); the promotion pass, `:1358`–`1375` | the same grep; `grep -n "shadow" mycelium-wasm-host/src/provisioner.rs` |
| The runtimes | `WasmComponentRuntime::install` (`runtime.rs:701`), `BlobRuntime::install` (`runtime.rs:1117`) | `grep -rn "async fn install" mycelium-wasm-host/src` |
| The library one-shot door | `WasmHost::provision` / `provision_with_fuel` / `provision_for` (`mycelium-wasm-host/src/host.rs:655`–`696`) | `grep -rn "verify_artifact(" mycelium-wasm-host/src` (outside tests: `host.rs:676`, `runtime.rs:726`, `:1092`, `mesh_source.rs:257`, `http_source.rs:114`, `tools.rs:328`), and the streamed checks `grep -rn "hasher.finalize" mycelium-wasm-host/src` (`runtime.rs:1081`, `DiskStagedSource::try_stage` at `http_source.rs:551`) |
| The hand-wired install the operator documents *(review round 1, M1)* | `InstallableCatalog::resolve_best` (`catalog.rs:680`), then `verify_provenance` on that one entry, then `WasmHost::provision`: `docs/operations/artifacts.md:374`–`389`, `examples/coop/src/bin/catalog.rs:137`–`147` and its late joiner's `:239`–`268`, `examples/coop/src/bin/catalog_viz.rs:315`–`342`, `examples/coop/src/bin/mcp_toolgrowth.rs:160`–`186` | `git grep -n "resolve_best(" -- '*.rs' '*.md'` |
| The librarian *(round 1, L1)* | `sync_once` (`mycelium-wasm-host/src/librarian.rs:115`–`176`) publishes the manifest's rows whose `signer` field is its publisher's (`:163`); it compares the field and checks no signature | `grep -rn "publish_installable(" mycelium-wasm-host/src` |
| The stem's object-store mirror *(round 1, L1)* | `mycelium-wasm-host/src/bin/mycelium-stem.rs:243`–`249`: stages every manifest entry, whatever its signer, bounded by the unsigned `size_bytes` | `grep -rn "stage_artifact_bounded\|try_stage(" mycelium-wasm-host/src` |
| The artifact CLI *(round 1, L1)* | `tools::accept` (`tools.rs:149`) and `tools::publish` (`:169`): the publisher's and the reviewer's side, writing the manifest; `tools::verify` (`:302`) checks a library | `grep -n "^pub fn" mycelium-wasm-host/src/tools.rs` |
| `[[serve]]` *(round 1, L1)* | `serve::is_live_here` (`mycelium-wasm-host/src/serve.rs:14`–`18`): registers a prompt skill while `cap/{self}/{while_live}` resolves | `grep -rn "while_live" mycelium-wasm-host/src` |
| The stem's staging and re-serving | `stem.rs:583`–`597` (stage), `:477`–`479` (`serve_artifacts` re-serves the stage) | `grep -n "try_stage\|serve_artifacts" mycelium-wasm-host/src/stem.rs` |
| The stem's provenance and reviewer setup | `stem.rs:520`–`556`; the attached policy compared at `:372`–`388` | `grep -n "require_provenance\|require_reviewers\|accept_unsigned" mycelium-wasm-host/src/stem.rs` |
| The gateway publish route | `gw_publish`, `mycelium-wasm-host/src/gateway.rs:69`–`135`, mounted at `mycelium-wasm-host/src/bin/mycelium-stem.rs:194`–`203` | `grep -rn "verify_provenance(" mycelium-wasm-host/src src` (non-test callers: `gateway.rs:86`, `provisioner.rs:730`, `tools.rs:319`) |
| The catalogue reader | `InstallableCatalog::from_kv`, `catalog.rs:655`–`669` | `grep -rn "INSTALLABLE_PREFIX" mycelium-wasm-host/src` |
| Activations | `activation::hook_with_egress`, `activation.rs:288`–`310`, given to the blob runtime at `stem.rs:506`–`509` | `grep -n "provides.namespace" mycelium-wasm-host/src/activation.rs` |
| The MCP bridge | `runtime.rs:745` (`tool/*` and not a shadow), registered unconditionally with `register_mcp_tool_unstoppable` at `:861`; the newest registration of a name serves it (`src/agent/mcp.rs:211`) | `grep -n "bridge_tool\|register_mcp_tool" mycelium-wasm-host/src/runtime.rs` |
| Execution of a hosted kind | `protected_here` (`src/agent/provider_enforcement.rs:1015`), `derive` (`:1122`–`1153`), the door `hosted_capability` (`:503`), reached from `rpc_rx` (`src/agent/rpc.rs:292`) | `grep -rn "HOSTED_CAPABILITY_KIND_PREFIX" src` |
| Demand | `requirement_filters` and `demand_snapshot`, scanning `req/` at `src/agent/demand.rs:23` and `:56`; read at `provisioner.rs:1428`–`1440` | `grep -n "demand(\|requirement_filters" mycelium-wasm-host/src/provisioner.rs` |
| Reserved names | `eligibility` (`llm-meta`, `provisioner.rs:771`); `advertise_capability` (`schedule`, `src/agent/capability_handle.rs:99`, `src/capability.rs:508`); the shadow suffix (`catalog.rs:623`, `:659`; `provisioner.rs:1391`) | `grep -rn "reserved_namespace\|reserved_capability_namespace\|names_the_shadow_lane" src mycelium-wasm-host/src` |
| A trust list changed in process | `require_provenance` (`provisioner.rs:724`) — any later call. A stem cannot: its provisioner moves into the ticker task (`stem.rs:569`) and `Stem` has no setter; SIGHUP calls only `reload_egress_hosts` (`mycelium-wasm-host/src/bin/mycelium-stem.rs:300`); the gateway route's trusted list is fixed at start (`:195`–`203`) | `grep -n "require_provenance\|reload" mycelium-wasm-host/src/stem.rs mycelium-wasm-host/src/bin/mycelium-stem.rs` |

*The table.* Each code cell is where the decision is made today; *(SR4)* marks a test this audit added.

| Decision | Entry point | Checked where | Test | Gap, and where it went |
|---|---|---|---|---|
| **Integrity** | Both runtimes | the digest before instantiation (`runtime.rs:726`) and before placement (`:1092`; a ranged pull's streamed hash, `:1081`); `verify_artifact` (`artifact.rs:129`) | `provision_fetches_and_verifies_before_instantiating` (`host.rs:798`), `verify_passes_on_match_and_fails_on_tamper` (`artifact.rs:400`) | none |
| Integrity | Staging and the mesh | each source verifies what it returns: a whole pull at `mesh_source.rs:257`, a staged pull by its streamed hash in `DiskStagedSource::try_stage` (`http_source.rs:551`) | `a_mesh_stem_stages_only_the_kinds_it_declares` (`stem.rs:1366`) | Bytes are **staged before provenance** at two sites — the stem's tick (`stem.rs:583`–`597`) and the stem's object-store mirror (`mycelium-wasm-host/src/bin/mycelium-stem.rs:243`–`249`, every manifest entry whatever its signer) — each bounded by the unsigned `size_bytes` hint, and what the tick stages is **re-served to peers** (`stem.rs:477`–`479`): **CR7 item 1**, planned (its exit, "not staged", covers the re-serving; the mirror is added to its citation) |
| Integrity | A placed blob reused | `dest.exists()` reuses a placed file by its content-addressed name **without re-hashing it** (`runtime.rs:1162`–`1167`) | `blob_install_reuses_an_already_placed_artifact_without_a_source` (`runtime.rs:1710`) | No row: the placement root is node-local, inside the node's own trust boundary (no peer writes it). Stated here |
| Integrity | `WasmHost::provision_for` and the hand-wired install | digest checked (`host.rs:676`) | `provision_for_instantiates_an_unsigned_unaccepted_proposal_with_no_check` *(SR4)* | none for integrity; see authenticity |
| **Authenticity** | Demand and presence passes | `provenance_ok` (`provisioner.rs:729`–`731`) at `:1411` and `:1551`, each before eligibility and the draw; `verify_provenance` over kind, artifact, requirements and `provides` under a domain tag (`catalog.rs:152`–`166`, `:185`–`197`) | `require_provenance_refuses_unsigned_but_installs_trusted_signed` (`provisioner.rs:2800`), `provenance_binds_the_whole_entry_not_just_the_bytes` (`catalog.rs:854`), `requirements_round_trip_and_are_bound_by_provenance` (`:881`), `demand_confers_no_installation_authority_only_a_trusted_signature_does` *(SR4)* | `size_bytes` and `est_install_secs` are outside the signature and set the budget (`provisioner.rs:795`) and the ranking (`:1604`; `catalog.rs:680`): **CR7 items 1 and 2** |
| Authenticity | The library `Provisioner` | `provenance_ok` is true for an empty list (`provisioner.rs:730`); with a host policy attached, an unconfigured provisioner is refused `policy_provenance` (`:822`–`848`); under a profile requiring the `host.*` ids, `Provisioner::new` without an attachment is refused (`:414`) | `without_require_provenance_demand_installs_an_unsigned_gossiped_line` *(SR4)*, `a_provisioner_looser_than_the_attached_policy_installs_nothing` (`provisioner.rs:2241`), `a_late_provisioner_is_refused_under_a_profile_requiring_the_host_ids` (`secure_profile_tests.rs:141`) | Unsigned lines install by default where no policy is attached and no profile requires one: **CR7 item 4** (§5 D13, decided) |
| Authenticity | The stem | `[hosts]` validation refuses an empty `trusted_publishers` unless `accept_unsigned`, and both at once (`src/capability_config.rs:1619`–`1630`); the stem passes the keys to `require_provenance` (`stem.rs:520`–`540`); `host.install_signed` (`src/agent/host_policy.rs:345`), required by both profiles since SR3 | `a_hosts_table_without_trusted_publishers_is_refused_unless_it_opts_out` (`capability_config.rs:2424`), `install_signed_names_the_provenance_setting` (`host_policy.rs:723`), `a_stem_accepting_unsigned_entries_is_refused_under_secure_single_domain` *(SR4)* | none under the production profiles; under any other, `accept_unsigned` is said at start (`stem.rs:530`) and reads *not_configured* |
| Authenticity | The gateway publish route | an unsigned, untrusted or unverifying line is 403, a librarian's key 409 (`gateway.rs:76`–`95`); scope `artifact:publish` (`authz.rs:515`) | `a_signed_entry_reaches_a_second_node_and_the_refusals_are_by_name` (`tests/gateway.rs:20`), `a_node_with_no_trusted_publishers_admits_nothing` (`:119`) | It republishes any line ever signed (no currency): **CR7 item 3** |
| Authenticity | `WasmHost::provision_for` | **none**: `resolve_best` (`catalog.rs:680`) picks by the unsigned hint and the host instantiates it (`host.rs:691`–`694`) | `provision_for_instantiates_an_unsigned_unaccepted_proposal_with_no_check` *(SR4)* | **SR8, closed on evidence** (2026-12-20): `provision_for` deprecated since 2.44.0, removed at 3.0.0, pointing at `Provisioner` and `resolve_trusted`; the pin is kept, under `#[allow(deprecated)]` |
| Authenticity | The hand-wired install (the operations guide and three coop examples) | `resolve_best` chooses first, then `verify_provenance` is read on that one entry, then `WasmHost::provision`: **choose-then-check**, #736's defect. Any member's unsigned, smaller line is the one chosen; the guide's `assert!` panics and `mcp_toolgrowth` retries the same choice for ever. A trusted *proposal* goes live, not into the shadow lane; no eligibility | none — from code reading, not run | **SR8, closed on evidence** (2026-12-20): `InstallableCatalog::resolve_trusted` filters before it chooses; the guide and the three examples, `catalog`'s late joiner included, choose through it (`resolve_trusted_never_returns_an_unsigned_or_unaccepted_line_even_when_cheaper`, `a_gossiped_smaller_unsigned_line_does_not_stall_the_install`) |
| Authenticity | The librarian | publishes manifest rows whose `signer` field is its publisher's (`librarian.rs:115`–`176`); no signature check | none | No row: the manifest is the operator's own library, signed by its CI, and every reader checks the signature (`provenance_ok`, the route); a forged row it publishes installs nowhere that requires provenance |
| Authenticity | The artifact CLI | `tools::publish` signs (`tools.rs:169`); `tools::accept` co-signs any proposal the reviewer selects (`:149`); `tools::verify` checks a library against given keys (`:302`) | the `tools.rs` tests | none: the publisher's and reviewer's side, where a key is held on purpose |
| Authenticity | The catalogue reader | `from_kv` ignores the key; a line is read whatever key holds it (`catalog.rs:657`) | none | A copy at another key survives the tombstone of its own: **CR7 item 3**, and the owner-signed inventory's `installable/…` row says "the key is not compared with the body" |
| **Authorisation (namespace)** | Both passes, the route, staging | **not found.** Any trusted key may sign any `(ns, name)`; `operator_publishers` sets fuel only (`runtime.rs:36`–`43`, D19) | `any_trusted_publisher_may_provide_any_name_and_an_unsigned_hint_chooses_between_them` *(SR4; reworked by SR5 as `an_unbound_trusted_publisher_still_installs_this_release_and_is_counted`)* | **Proposed row SR5** (closed, rev 0.6), with CR7's rollback sequence (below) |
| Authorisation | Names with substrate meaning | `llm-meta/…` refused at eligibility (`provisioner.rs:771`); `schedule/…` refused only at advertise (`capability_handle.rs:99`), so it installs and serves unadvertised; `locality/self` refused only at advertise (`capability_name_problem`, `src/capability.rs:521`), other `locality/…` names not at all; `prov-shed/…` and `artifact/…` (`librarian.rs:27`) not closed | `an_entry_providing_a_model_metadata_ad_is_never_installed` (`provisioner.rs:5119`), `a_line_in_a_namespace_closed_at_advertise_is_refused_at_eligibility_and_never_served` *(SR4)* | **Proposed row SR9** (closed at eligibility, for every publisher) |
| Authorisation | What a name reaches (`[[serve]]` included) | the KV subtree is per `(node, namespace)` (`confine.rs:74`–`85`, `runtime.rs:332`–`336`); an `[[activation]]` is dispatched by `(ns, name)` (`activation.rs:307`–`310`); a `tool/{name}` install is the MCP tool `{name}` (`runtime.rs:745`); a rule names `cap:{ns}/{name}` or `tool:{name}` (`src/agent/mod.rs:401`); a `[[serve]]` prompt skill is registered while `cap/{self}/{while_live}` resolves (`serve.rs:14`–`18`) | `a_component_cannot_escape_its_subtree` (`host.rs:1022`), `a_declared_activation_runs_after_placement_and_its_probe_gates_the_capability` (`stem.rs:1671`), `an_installed_tool_component_is_bridged_as_an_mcp_tool` (`provisioner.rs:3336`) | Each is reached by whichever trusted key's bytes hold the name: **SR5** narrows all five; a forged `cap/{self}/…` also starts a `[[serve]]` skill: **CR4** |
| **Reviewer acceptance (D20)** | The demand pass | an unaccepted proposal installs only under `{name}.shadow` and only with demand (`provisioner.rs:1447`–`1476`); acceptance by a listed reviewer over the publisher's signature (`catalog.rs:228`–`244`); promotion withdraws the shadow (`:1358`–`1375`); the stem sets reviewers from `[hosts].trusted_reviewers` (`stem.rs:553`–`556`); the presence pass keeps no floor with a proposal (`:1542`) | `a_proposed_entry_loads_only_into_the_shadow_lane_until_a_listed_reviewer_accepts_it` (`provisioner.rs:3168`), `a_shadow_lane_tool_proposal_is_not_registered_as_an_mcp_tool_until_accepted` (`:3265`), `acceptance_is_verifiable_by_a_listed_reviewer_and_a_forged_one_fails_by_name` (`catalog.rs:1106`) | `WasmHost::provision_for` reads no proposal flag: **SR8**, *closed on evidence* 2026-12-20 (deprecated; `resolve_trusted` never chooses an unaccepted proposal) |
| Reviewer acceptance | The shadow lane's execution | the same runtime and `install_state` as a live install, so the same fuel (by signer), deadline and memory limit (`provisioner.rs:1043`–`1047`, `runtime.rs:710`–`754`); its kind `cap.invoke/{ns}/{name}.shadow` is protected work decided as its own resource (`provider_enforcement.rs:1015`, `:1122`) | `a_shadow_lane_install_runs_under_the_live_lanes_fuel_and_in_its_own_kv_subtree` *(SR4; renamed and flipped by SR6)*, `a_hosted_capability_is_derived_from_its_kind` (`src/agent/hosted_capability_door_tests.rs:602`, the `.shadow` name at `:626`) | The shadow keeps the entry's namespace, so it reads and writes the **incumbent's KV subtree** and emits in its signal family: row **SR6**, *closed on evidence* 2026-12-20 (a shadow keeps `{ns}.shadow`'s subtree and family) |
| **Confinement** | Every install | SR3's table | SR3's | SR3's *not built*, unchanged |
| **Lifecycle** | A publisher's revocation | **not found**: the signed message has no sequence, expiry or revocation (`catalog.rs:152`–`166`); withdrawal is a tombstone; a live install stays after its line leaves the catalogue (`provisioner.rs:1023`–`1033`) | none | **CR7 item 3**, planned; a running install is not stopped by a revocation (**D9**, decided) |
| Lifecycle | A trust list changed in process | each round reads provenance for new installs only (`:1411`, `:1551`); nothing re-reads it for what is hosted | `a_live_install_is_not_re_decided_when_the_trust_list_changes` *(SR4; renamed and reworked by SR7 to `a_trust_list_cannot_be_narrowed_under_a_live_install`)* | **SR7, closed on evidence** (2026-12-20): after a provisioner's first round `require_provenance` and `require_reviewers` are refused by name and the list is unchanged, so a library's list cannot change in process either (a stem's never could). Nuance: a live install **is** re-decided at its next probe failure, since the withdraw-and-reinstall (`provisioner.rs:1328`–`1346`) goes through provenance again (from code reading, not run) |
| Lifecycle | A restart | `Hosted` is in memory only (`provisioner.rs:327`); a new provisioner starts from the catalogue and reads provenance afresh; a stem's `[hosts]` is read at start | `a_provisioner_started_again_re_decides_against_its_own_trust_list` *(SR4)*, `a_restarted_stem_dispatches_only_to_the_current_build` (`stem.rs:1534`) | none: a restart re-decides (settled by test, was *inferred*) |
| **Demand confers no authority** | The demand pass | provenance before demand is read (`provisioner.rs:1411`, demand at `:1428`); demand is unsigned `req/` (`demand.rs:23`, `:56`) | `demand_confers_no_installation_authority_only_a_trusted_signature_does` *(SR4)*, `demand_snapshot_counts_unique_demand_and_providers` (`demand.rs:130`) | Holds wherever provenance is required. Without it, demand plus any gossiped line installs (`without_require_provenance_…` *(SR4)*): **CR7 item 4**; under `accept_unsigned` the profiles refuse the stem (SR3; *(SR4)* test above). A forged `req/` still chooses *which* trusted line and *when*: **CR4** |
| **Install separate from execute** | A member's direct call | at an enforcing provider every `cap.invoke/…` kind is decided (`provider_enforcement.rs:1015`, `:1122`; door `:503`; `rpc.rs:292`) | `a_members_direct_call_of_a_hosted_capability_is_decided_at_an_enforcing_provider` (`hosted_capability_door_tests.rs:247`), `the_bridge_is_decided_once_and_a_direct_call_is_decided_as_the_member` (`tests/hosted_capability_enforcement.rs:171`) | With enforcement off and no cohort budget, a direct call is not decided (`with_enforcement_off_a_hosted_capability_call_is_as_it_was`, `:433`); `prov.enforcement` is required by both profiles, so it is a stated limit, no row |
| Install separate from execute | The MCP bridge | a call is decided once, as the client, by the MCP tool loop, and handed over in process (`runtime.rs:854`–`880`); a shadow is never bridged (`:745`). **But the registration is unconditional** (`register_mcp_tool_unstoppable`, `:861`) and the newest registration of a name serves it (ER10, `src/agent/mcp.rs:211`), so an installed `tool/x` takes `x` over from the operator's `[[mcp_bridge]]` tool or the application's native one; a gateway-hosted tool and a declared bridge register only into a vacant name (`src/agent/mcp_handle.rs:183`, `:304`) | `a_shadow_lane_tool_proposal_is_not_registered_as_an_mcp_tool_until_accepted` (`provisioner.rs:3265`), `an_installed_tool_takes_over_a_name_the_node_already_serves` *(SR4, round 1)* | **Proposed row SR10** (round 1, M2; apart from SR5, since a publisher rightly bound to `tool` still takes a name the node holds) |
| Install separate from execute | Activations | **for a blob with an `[[activation]]`, installing is executing**: the operator's command (never the catalogue's) runs at placement, pre-authorised by the operator's declaration, with no per-install decision; it runs only on placed, verified bytes, confined where `[activation.confine]` is set, which both profiles require (SR3's `stem.activation_confined`) | `a_declared_activation_runs_after_placement_and_its_probe_gates_the_capability` (`stem.rs:1671`) | Which publisher's bytes it runs on is **SR5** |

*The three questions the first pass left open, settled by test:*

- **Is a placed install re-decided against a changed trust list?** In process, **no**:
  `a_live_install_is_not_re_decided_when_the_trust_list_changes` (SR4's pin, since renamed
  `a_trust_list_cannot_be_narrowed_under_a_live_install` and reworked by SR7) kept a live install serving after
  `require_provenance` dropped its publisher; each round reads provenance only before a new install. One exception, from
  code reading: a live install whose probe fails is withdrawn and reinstalled, and the reinstall reads provenance again.
  **A restart re-decides**: `a_provisioner_started_again_re_decides_against_its_own_trust_list` (nothing hosted survives
  a provisioner; a restart under a narrowed list installs nothing, and under the old one installs). A stem cannot change
  its list in process — its provisioner moves into the ticker task and `Stem` has no setter, SIGHUP calls only
  `reload_egress_hosts`, and the gateway route's list is fixed at start — so for a stem the answer is *yes, by restart*;
  the library case is SR7. *Since closed by SR7 (2026-12-20): after the first round both setters are refused by name and
  the list is unchanged, so a change of list is a new `Provisioner` or a restart, which re-decides.*
- **Is the shadow lane bounded and confined as a live install is?** **Bounded: yes**, the same fuel by signer, deadline
  and memory limit (one runtime, one `install_state`), and its kind is decided at an enforcing provider as its own
  resource. **Confined: as a live install of its namespace is, which is the gap**: it writes the subtree the accepted
  incumbent reads (SR4's pin, since renamed `a_shadow_lane_install_runs_under_the_live_lanes_fuel_and_in_its_own_kv_subtree` and flipped): SR6. Its
  emits fall in the namespace's family `comp/{ns}/…` by the same `install_state`; **that half is from code reading and
  not pinned** (no fixture emits). *Since closed by SR6 (2026-12-20): a shadow is confined to `{ns}.shadow`, and the
  emit half is pinned at the instance's constructor.*
- **Under `accept_unsigned`, does demand plus any gossiped line install, and do the profiles refuse it?** Demand plus an
  unsigned line installs wherever no provenance is required
  (`without_require_provenance_demand_installs_an_unsigned_gossiped_line`); a stem with `accept_unsigned` is **refused
  at start** under `secure-single-domain` rev 7, naming `host.install_signed` and `hosts.accept_unsigned`
  (`a_stem_accepting_unsigned_entries_is_refused_under_secure_single_domain`). Under any other profile it is said at start
  and reads *not_configured*.

*The characterisation tests added* (each passes on today's code and was seen failing against a planted change; none is
`#[ignore]`d; a later row that changes the behaviour changes the pin in the open; the eight provisioner tests wait on
the installs' own resolution, `installs_resolved` (through `sr4_settled`), not a fixed window; four of them first await
demand through the module's older helper `declare_and_await_demand`, a poll of a structural condition bounded at one
second (40 × 25 ms), and the takeover test keeps one bounded poll for a native tool's KV registration, which has no
notifier; the `host.rs` and `secure_profile_tests.rs` tests wait on no install): in `mycelium-wasm-host/src/provisioner.rs`,
`demand_confers_no_installation_authority_only_a_trusted_signature_does`,
`without_require_provenance_demand_installs_an_unsigned_gossiped_line`,
`any_trusted_publisher_may_provide_any_name_and_an_unsigned_hint_chooses_between_them` (reworked by SR5 to `an_unbound_trusted_publisher_still_installs_this_release_and_is_counted`),
`a_line_in_a_namespace_closed_at_advertise_is_refused_at_eligibility_and_never_served`,
`a_live_install_is_not_re_decided_when_the_trust_list_changes` (renamed and reworked by SR7 to `a_trust_list_cannot_be_narrowed_under_a_live_install`),
`a_provisioner_started_again_re_decides_against_its_own_trust_list`,
`a_shadow_lane_install_runs_under_the_live_lanes_fuel_and_in_its_namespaces_kv_subtree` (renamed by SR6 to `a_shadow_lane_install_runs_under_the_live_lanes_fuel_and_in_its_own_kv_subtree`) and (`gateway` builds)
`an_installed_tool_takes_over_a_name_the_node_already_serves` (rewritten by SR10 to `an_installed_tool_does_not_take_a_name_the_node_already_serves`); in `mycelium-wasm-host/src/host.rs`,
`provision_for_instantiates_an_unsigned_unaccepted_proposal_with_no_check`; in
`mycelium-wasm-host/src/secure_profile_tests.rs`, `a_stem_accepting_unsigned_entries_is_refused_under_secure_single_domain`.

*The gaps, and where each went.* Held by a row that already exists: staging before provenance, at the stem's tick and
its object-store mirror, and re-serving the stage (CR7 item 1); ranking and the budget on unsigned hints (CR7 items 1
and 2); no sequence, expiry or revocation, a withdrawn or copied line replayed, the route republishing an old line (CR7
item 3); the library's unsigned default (CR7 item 4, D13); a running install outliving a revocation (D9); a forged
`req/` choosing which trusted line and when, and a forged `cap/{self}/…` starting a `[[serve]]` skill (CR4). Stated, no
row: a placed blob reused without re-hashing (node-local); a direct call undecided with provider enforcement off (the
profiles require it); the librarian publishing its manifest's rows by the signer field (every reader checks the
signature). New, proposed below: SR5–SR10.

<a id="sr5"></a>

#### SR5 · A publisher bound to the namespaces it may provide *(closed on evidence)*

**State (2026-12-20):** *closed on evidence* (built 2026-12-20 in two stacked PRs, #1058 — the enforcement in the library — then #1059, the configuration, the guarantee and the stem — decided 2026-12-19 as recommended; evidence below); proposed by SR4. **Its refusal half (issue #1060) built 2026-12-21, #1075** (`deprecations.md` §243): a trusted key no binding names is refused `namespace_not_bound` at both passes, the publish route (403), staging and `resolve_bound`; the evidence row for decision (1) below. Built ahead of CR7, which stays where it was planned (*after wave 1b*); the check is shaped so CR7's per-(publisher, name) sequence is compared within one key. (Was *buildable*.)

**The gap.** Any key in `[hosts].trusted_publishers` may sign a line for any `(ns, name)`, and the line is installed
(`any_trusted_publisher_may_provide_any_name_and_an_unsigned_hint_chooses_between_them`). What a name reaches comes with
it: the namespace's KV subtree on the node, the operator's `[[activation]]` for that name, the MCP tool of that name,
a `[[serve]]` skill gated on it, and every authority rule written for `cap:{ns}/{name}` or `tool:{name}`. (Substrate
namespaces closed for every publisher are SR9; an installed tool displacing a name the node holds is SR10.)

**The interaction with CR7.** CR7 item 3 keeps the highest sequence a reader has verified **per publisher and name**.
That orders one publisher's lines; it does not bind a second trusted key, whose line for the same `(ns, name)` carries a
sequence nothing compares, and which today wins on an unsigned size hint (CR7 item 2 makes the hint signed, but the
second key still competes). The binding settles which keys may hold the name at all; CR7's sequence then orders lines
within one key.

**The promise** (who promises what, about whom). A publisher's signature is a promise about its own artifact: "these
bytes, as `ns/name`". It cannot promise its own authority over a namespace; that would be a grant it issues to itself. The
party that can promise whom it accepts for a namespace is the **installing node's operator, about its own node**, which
is where the rest of `[hosts]` already sits. So the binding is node-local configuration read at the receiver, never a
field of the signed line:

- `[hosts].publisher_namespaces`, a table from a key in `trusted_publishers` to the namespaces (or `ns/name` patterns)
  it may provide. `provenance_ok` refuses a line whose signer is not bound to its `provides.namespace`, by name
  (`namespace_not_bound`), counted and traced, at both passes; the gateway route refuses it 403; CR7 item 1's staging
  filter inherits it.
- Where two bound keys hold lines for one name, the node installs the line of the key that comes first **in
  `trusted_publishers`' order** (a TOML array is ordered; the `publisher_namespaces` table is not) and counts the other
  as `contested`; CR7's sequence is compared within one key.
- `host.install_signed` (or a new id, decision 3) reads *not_configured* while a trusted key is unbound.

**Fail-first tests.** `a_publisher_not_bound_to_a_namespace_is_refused_at_both_passes_and_the_route` (today the unbound
second key installs: SR4's pin flips); `two_bound_publishers_for_one_name_install_the_first_in_trusted_order_and_count_the_other`.

**Size:** M (configuration, validation, two passes, the route, the guarantee; a `deprecations.md` § for the refusal).

**Decisions needed.** (1) An unbound trusted key: refused at once, or counted for one release and then refused (the
project's counter-then-refusal pattern). *Recommendation:* counted for one release, then refused, with an unbound key
reading *not_configured* from the start so the profiles can require the binding in the release that refuses. (2) The
grain: namespace, or `ns/name` patterns. *Recommendation:* namespace, with `ns/name` allowed, since a tool namespace
(`tool`) is shared by unrelated tools. (3) Whether `host.install_signed` covers the binding or a new id
`host.install_namespaced` does. *Recommendation:* a new id, so a profile revision can require it on its own schedule.

**Decided 2026-12-19** (the lead, under delegation): all three as recommended. (1) Counted and warned for one release,
then refused; an unbound key reads *not_configured* from the start. (2) Namespace, with `ns/name` patterns. (3) A new id,
`host.install_namespaced`. *Why, in promises:* the signature stays the publisher's promise about its own bytes; whom the
node accepts for a namespace is its operator's promise about the node, made in `[hosts]`; counting before refusing is
how new refusals ship (identity-and-lifecycle §9 O3, O5, O6), so an operator sees the effect a release before it binds; a new id
leaves `host.install_signed`'s meaning, which both production profiles require, unchanged. A contested name goes to the first
key in `trusted_publishers`' order, the one ordered thing the operator wrote. Built last, beside CR7 (§3).

**Evidence (2026-12-20), each promise of the decided row beside what delivers it:**

| Promise | Delivered by |
|---|---|
| "the binding is node-local configuration read at the receiver, never a field of the signed line" | `[hosts].publisher_namespaces` (`HostsDecl`, `src/capability_config.rs`); in code `Provisioner::bind_publishers(PublisherBindings)` (`mycelium-wasm-host/src/provisioner.rs`, `catalog.rs`). The signed message is unchanged: no field was added to `InstallableEntry` or its encoding |
| "a table from a key in `trusted_publishers` to the namespaces (or `ns/name` patterns) it may provide" — decision (2): "Namespace, with `ns/name` patterns" | `BTreeMap<String, Vec<String>>`, each pattern a `mycelium::capability::NamespacePattern` (`src/capability.rs`): `ns` covers every name in it, `ns/name` one; no wildcard and no prefix match (`a_namespace_pattern_covers_its_namespace_or_its_one_name_and_a_malformed_one_is_refused`). The brief's validation: `validate_publisher_namespaces` refuses, naming the key, a key not in `trusted_publishers` (compared as keys), one key bound twice under two spellings, a key bound to `[]`, and a malformed pattern (empty segment, a second `/`, white space, `*`, a substrate namespace) — `publisher_namespaces_are_validated_against_the_trusted_keys_and_the_pattern_grammar`, seen failing first with the check planted out (every case validated) |
| "`provenance_ok` refuses a line whose signer is not bound to its `provides.namespace`, by name (`namespace_not_bound`), counted and traced, at both passes" | Read after `provenance_ok`, so the signer is the key and not a claim (`Provisioner::standing`, `PublisherBindings::standing`): the demand pass refuses it just before eligibility, where it would otherwise act (an idle line counts nothing, as eligibility's tripwire), and the presence pass drops it from the candidates; traced `namespace_not_bound` under `prov.demand_response` (rev 6) and `prov.presence_floor` (rev 7), counted `mycelium_artifact_namespace_not_bound_total{pass}` and `binding_counts()`. `prov.provenance` rev 3 lists the refusal. Not inside `provenance_ok` itself: it stays the signature check, and the binding is a second, named answer |
| "the gateway route refuses it 403" | `artifact_router_with_bindings` (`gateway.rs`): after `verify_provenance`, a bound-elsewhere signer is **403 `namespace_not_bound`**, the detail naming the key's binding and the line's `ns/name`, nothing written, counted `{pass="publish"}`. The stem binary mounts it with its `[hosts]` bindings (`bin/mycelium-stem.rs`); `artifact_router` is kept and reads no binding (documented) |
| "CR7 item 1's staging filter inherits it" | CR7 item 1 is not built (staging reads no provenance). Its filter's home, `stageable` (`stem.rs`), now refuses a line whose verified signer is bound elsewhere (`Provisioner::refused_by_binding`, which verifies first), so it is neither pulled nor re-served; an unsigned or unbound line still stages until CR7 item 1 — `a_stem_stages_no_line_the_provisioner_refuses_by_name`, extended and seen failing first with the call planted out |
| "`a_publisher_not_bound_to_a_namespace_is_refused_at_both_passes_and_the_route` (today the unbound second key installs: SR4's pin flips)" | that test (`provisioner.rs`): one key bound to `text/echo` signs `text/echo`, `text/upper` and `route/plan`; demand for `text/upper` installs nothing (traced, counted), the same node then installs `text/echo` (the control); a floor on `route/plan` installs nothing (traced, counted once a round); the stem's staging check refuses both; the route answers 403 for both and 200 for `text/echo` (`gateway` builds). Seen failing first with `PublisherBindings::standing` planted to read a bound-elsewhere key as unbound (`text/upper` installed). **SR4's pin**: decision (1) keeps an unbound key's old reading for one release, so the pin does not flip for unbound keys; it is reworked honestly as `an_unbound_trusted_publisher_still_installs_this_release_and_is_counted` (the hint still chooses between two unbound keys, and the install is counted), and the flip is pinned for bound keys by the next test |
| "Where two bound keys hold lines for one name, the node installs the line of the key that comes first in `trusted_publishers`' order … and counts the other as `contested`" | `PublisherBindings::first_bound`, read by both passes (`Provisioner::name_holders`, once a round, per name) and by `InstallableCatalog::resolve_bound` — one rule: of the loadable, verified lines for a name, the bound key with the lowest index in the trusted list holds it; another key's line for that name is refused `contested` (traced; `mycelium_artifact_publisher_contested_total{pass}`). Decided on the lines, not the node, so every node with the same lists picks the same key's line **for a new install**. **It decides a choice, not what a node already runs** (review round 1, M1, decided by the lead): a node that installed a later key's line before the first key's line arrived keeps it until a probe failure, a withdrawal or a restart — the first key's line waits behind the held name (ER4) — pinned by `a_name_held_from_a_later_bound_key_is_kept_when_the_first_keys_line_arrives` (seen failing first with `name_holder` planted to report no holder). Counted only where the node would act: the presence pass reads the binding after its name-held check (review round 1, M2; `a_node_holding_a_name_counts_no_contest_while_its_floor_is_unmet`, seen failing first with the old order: `contested` counted once a round on a node that held the name). Two readings the decision left open, taken here and stated in §240: a bound key also holds a name against an **unbound** key (the unbound one is what next release refuses); a **proposal** holds no name and is never contested (it loads only into the shadow lane) |
| "`two_bound_publishers_for_one_name_install_the_first_in_trusted_order_and_count_the_other`" | that test: both keys bound to `text`, the second's line cheaper by its hint and first in the catalogue. Trusted `[first, second]`: the first's bytes install at the presence pass and at the demand pass (each on its own node), the second's counted and traced `contested`; trusted `[second, first]`: the second's; the second bound and the first unbound: the second's; `resolve_bound` agrees in all three, and `resolve_trusted` (no binding) still takes the hint. Seen failing first with `first_bound` planted to `None` (the second's bytes installed on the hint) |
| "CR7's sequence is compared within one key" (the brief) | Once a bound key holds a name, the candidates for it are that key's lines only, and the cheapest is chosen among them (`resolve_bound`'s and the presence pass's ranking run after the contest): CR7 item 3's per-(publisher, name) sequence will compare lines of one key at that point, never across keys. Between **unbound** keys nothing changes this release; from the release that refuses an unbound key, every surviving line for a name is one key's |
| decision (1): "Counted and warned for one release, then refused; an unbound key reads *not_configured* from the start" | A trusted key no binding names keeps the old reading: its lines install, each install it starts warned and counted (`mycelium_artifact_publisher_unbound_total{at="install"}`, `binding_counts().unbound_installs`), and the publish route counts it `{at="publish"}`; a stem warns once at start naming the unbound keys — `an_unbound_trusted_publisher_still_installs_this_release_and_is_counted`, seen failing first with the counter planted out. **The refusal applies only to a key the operator bound** (bound elsewhere: `namespace_not_bound`); an operator who binds nothing sees counts and no refusal. *Not_configured from the start:* `host.install_namespaced` below. **Then refused (#1060, #1075, 2026-12-21, §243):** `PublisherStanding::refuses` (`catalog.rs`) reads `Unbound` as `NotBound` is read, and every door reads it — the demand pass and the presence pass (`Provisioner::refused_by_standing`, traced `namespace_not_bound`), staging (`refused_by_binding`), the publish route (403, detail "has no binding on this node"), `resolve_bound`; the counter keeps counting, as refusals (`mycelium_artifact_publisher_unbound_total{at}` ∈ demand · presence · publish; `BindingCounts::unbound_refused`; `unbound_installs` retired at 0) — `an_unbound_trusted_publisher_is_refused_at_every_door` (was `…_still_installs_this_release_and_is_counted`), seen failing first per door with each door's check planted to read only `NotBound`; `resolve_trusted` and `artifact_router`, which read no binding, `#[deprecated]` **Superseded in 2.45.0 by the refusal half (#1060, §243):** an unbound key's lines are refused `namespace_not_bound` at every door, `unbound_installs` is deprecated and reads 0, and the counter counts refusals (`an_unbound_trusted_publisher_is_refused_at_every_door`). |
| "`host.install_signed` (or a new id, decision 3) reads *not_configured* while a trusted key is unbound" — decision (3): "A new id, `host.install_namespaced`" | `host.install_namespaced` (`src/agent/guarantee.rs`, `host_policy::install_namespaced`): *not_configured* for `accept_unsigned`, an empty list, or any trusted key `publisher_namespaces` does not name (keys compared as keys); *enforced* when every trusted key is bound; *not_applicable* with no host policy attached — `install_namespaced_reads_not_configured_until_every_trusted_key_is_bound`, seen failing first with the resolution planted to *enforced*. `host.install_signed` is unchanged (the same test asserts it). No profile requires the new id (decision 3's reason); the guarantee catalogue, the doctor's matrix rows, the shared-responsibility matrix and the feature registry carry it. **A provisioner cannot read looser than the report:** with a host policy attached that binds a key, a provisioner that does not bind it to the same patterns is refused at eligibility, `policy_binding` (`prov.eligible` rev 7; `a_provisioner_looser_than_the_attached_policy_installs_nothing`, extended, seen failing first with the arm planted out), as SR3's `policy_provenance` **Rev 2, in 2.45.0 (#1060, §243):** with an unbound key refused, the id resolves as `host.install_signed` does, *enforced* on every signed host, bound or not (`install_namespaced_reads_enforced_on_a_signed_host_bound_or_not_as_install_signed_does`, `src/agent/host_policy.rs`), and both production profiles require it (#1076, §246: `secure-single-domain` rev 8, `secure-multi-domain` rev 4). |
| a stem reads it (the brief) | `Stem::start` builds `PublisherBindings::from_hosts` and calls `bind_publishers` before the first round; `first_difference` names `publisher_namespaces` — `a_stem_binds_its_publishers_from_the_unit_file` (a key bound to `data` hosts `data/pack` and refuses `other/pack`), seen failing first with the stem's call planted out (both hosted) |
| an upgrade note; "a `deprecations.md` § for the refusal" | `docs/guide/deprecations.md` §240 and its index row: the count now, the refusal next release. The refusal's own section is §243 (2.45.0). |
| ***Not built*** | **Convergence of an already-held name to the first key** (review round 1, M1): a held install is not withdrawn when a bound key earlier in the list publishes the name — a catalogue change does not stop a running install (D9), and a member that tombstones and restores a line must not be able to force reinstalls; held installs move with critique plan CR7 item 3's currency, if anywhere. ~~The refusal of an unbound key~~ — *built* (#1060, #1075, §243); `host.install_namespaced` rev 2 then reads *enforced* on every signed host and resolves as `host.install_signed` does, so a profile revision can require it without refusing a node the profiles admit — that revision is a profile change of its own, issue #1076, after this stack — built: `secure-single-domain` rev 8 and `secure-multi-domain` rev 4 require it (`deprecations.md` §246; `the_production_profiles_require_install_namespaced_and_refuse_no_node_rev7_admitted`). A hand-wired install that chooses with `resolve_trusted` reads no binding, so from #1060 it chooses nothing (deprecated for `resolve_bound`); `WasmHost` driven without a `Provisioner` reads none either (stated in the guarantee). ~~`mycelium-artifact verify` and `verify_store` check provenance only~~ — *built* (#1081): `verify --unit <unit.toml>` reads one node's bindings and names each line it refuses, by the provisioner's rule (`PublisherStanding::refuses_install`); without `--unit` it still checks provenance only (a library has no node), and it does not report `contested`. The contest does not read node eligibility: a first key's line this node cannot host still holds the name here (decided on the lines, so nodes agree). CR7 itself (staging before provenance, signed ranking, sequence, expiry, revocation) is not built here |

**Entry points enumerated** (grep: `git grep -n "provenance_ok\|verify_provenance\|resolve_trusted\|trusted_publishers\|stageable"`
over `src/`, `mycelium-*/`, `examples/` and the docs' code; 175 hits outside `docs/`, read one by one). **Given the
treatment:** `Provisioner::provenance_ok`'s two callers, the demand pass and the presence pass (binding read after each);
`stageable` (staging); `gateway.rs`'s `verify_provenance` (the route, through `artifact_router_with_bindings`);
`resolve_trusted` (now `resolve_bound` with no binding, and `resolve_bound` reads them); the stem's two readers of
`trusted_publishers` (`Stem::start`, which binds; `first_difference`, which compares the field) and the binary's route
mount (`bin/mycelium-stem.rs`); `host_policy.rs`'s readers (the new guarantee beside `install_signed`, unchanged) and the
eligibility check against the attached policy (`provisioner.rs`, `policy_binding`). **Left, and why:** `object_store_source.rs`'s
`verify_store` and `tools.rs`'s `verify` (a library's own check, no node and no binding); `catalog.rs`'s and
`librarian.rs`'s own tests, and the coop examples' `verify_provenance` asserts and `catalog_viz`'s display (a check of a
line already chosen, as SR8 left them); the coop helper `trusted_line` (it calls `resolve_trusted`, a demo with one
publisher); `host_policy.rs`'s `admits_non_operator` (fuel, not namespaces); `rules.rs` (the descriptors, updated); the
unit-file fixtures and test configurations that name `trusted_publishers` (their keys stay unbound and are counted, as
this release intends). No hit in an SDK.

<a id="sr6"></a>

#### SR6 · The shadow lane's state apart from the incumbent's *(closed on evidence)*

**State (2026-12-20):** *closed on evidence* (built 2026-12-20 in #1055, decided 2026-12-19 as recommended; evidence below; line numbers at #1055's head);
proposed by SR4.

**The gap.** A proposal no reviewer accepted runs in the shadow lane under the live lane's fuel, deadline and memory,
and its calls are decided as its own resource, but it keeps the entry's namespace, so it reads and writes
`comp/{node}/{ns}/` — the accepted incumbent's state
(`a_shadow_lane_install_runs_under_the_live_lanes_fuel_and_in_its_namespaces_kv_subtree`, renamed by this row to `a_shadow_lane_install_runs_under_the_live_lanes_fuel_and_in_its_own_kv_subtree`) — and, from code reading
(not pinned), emits in the namespace's family `comp/{ns}/…`. D20's promise that the shadow takes no demand holds; the
incumbent's state is not protected from it.

**The promise.** The incumbent's state is what the node promises the incumbent's callers. An unaccepted proposal has
promised them nothing, and only a listed reviewer's acceptance lets it act for them. The node therefore confines a
shadow to a subtree and signal family of its own (for example the namespace `{ns}.shadow`, which `confine_kind`
accepts), so a comparison runs against the shadow's own state; that limit is stated. **The shadow's namespace must be
one no catalogue line can provide**: today the suffix is reserved only in a capability *name*
(`names_the_shadow_lane`, `catalog.rs:623`; `provisioner.rs:1391`), so a real namespace `text.shadow` would share the
shadow's subtree. SR6 refuses a line whose namespace ends `.shadow`, at `from_kv` and in `provision_round`, as the name
is refused.

**Fail-first tests.** `a_shadow_cannot_read_or_write_the_incumbents_subtree`: an accepted incumbent writes a key; a
shadow of the same name writes the same relative key; the incumbent's value is unchanged and the shadow reads only its
own (today SR4's pin shows the shadow's write at the incumbent's key). `a_catalogue_line_in_a_shadow_namespace_is_refused`
(today a `text.shadow/x` line is not refused; from code reading). An emit pin, `a_shadow_emits_only_in_its_own_family`, needs a fixture that
emits; the row adds one or states the half as unpinned.

**Size:** S. **Decision needed:** whether a shadow loses the incumbent's state for comparison. *Recommendation:* yes;
an operator who wants a shadow compared on real state accepts it.

**Decided 2026-12-19** (the lead, under delegation): yes, a subtree and signal family of its own, and a line whose
namespace ends `.shadow` refused. *Why:* the incumbent's state is the node's promise to the incumbent's callers; a
proposal no reviewer accepted has promised them nothing and must not be able to change what they read.

**Evidence (2026-12-20), each promise beside what delivers it:**

| Promise | Delivered by |
|---|---|
| "confines a shadow to a subtree and signal family of its own (for example the namespace `{ns}.shadow`, which `confine_kind` accepts)" | `state_namespace` (`mycelium-wasm-host/src/runtime.rs:348`, computed once per install at `:801`): `{ns}.shadow` (`provisioner::shadow_namespace`, `provisioner.rs:254`) when `ctx.shadow`, the entry's namespace otherwise; read by the first instance's state and by every replacement (`Served.ns`, `:882`, through `Served::fresh`; pinned by `a_shadows_replacement_instance_keeps_the_shadows_namespace`, `runtime.rs:1551`, seen failing first with `Served.ns` planted to the entry's namespace — review round 1, F1). Its advertised name and call kind are unchanged (`{ns}/{name}.shadow`) |
| "so a comparison runs against the shadow's own state; that limit is stated" | `docs/features/shadow-acceptance.md` ("A shadow keeps its own state … starting empty; accepting it gives it the incumbent's"), guide 16 gate 4, `deprecations.md` §237 |
| "`a_shadow_cannot_read_or_write_the_incumbents_subtree`: an accepted incumbent writes a key; a shadow of the same name writes the same relative key; the incumbent's value is unchanged and the shadow reads only its own" | that test (`provisioner.rs:5919`): an operator's live `text/echo` and an unaccepted proposal of `text/echo` (two builds of the echo fixture); the incumbent's `comp/{node}/text/last-input` keeps its value after the shadow's call, the shadow's lands at `comp/{node}/text.shadow/last-input` and is what the shadow reads back. Seen failing first on the unfixed code: the shadow's write replaced the incumbent's value |
| "(today SR4's pin shows the shadow's write at the incumbent's key)" — the pin flips | renamed in the open to `a_shadow_lane_install_runs_under_the_live_lanes_fuel_and_in_its_own_kv_subtree` (`provisioner.rs:5871`): the shadow's write is at `text.shadow`, nothing at `text` |
| "SR6 refuses a line whose namespace ends `.shadow`, at `from_kv` and in `provision_round`, as the name is refused" | `catalog::in_a_shadow_namespace` (`catalog.rs:631`); `from_kv` drops such a line, counted `mycelium_artifact_catalog_lines_refused_total{reason="shadow_namespace"}` (a sibling of `shadow_name`) and logged at debug (`:676`); `provision_round` refuses it `reserved_name` on the demand pass (`provisioner.rs:1412`), and a `[[presence]]` floor in such a namespace on the presence pass (`:1537`), which would otherwise install the line the demand pass refuses. `prov.demand_response` rev 5, `prov.presence_floor` rev 6 |
| "`a_catalogue_line_in_a_shadow_namespace_is_refused`" | that test (`provisioner.rs:5956`), both doors: nothing starts, two `reserved_name` records (demand and presence pass), and `from_kv` keeps only the `llm/weights` line. Seen failing first on the unfixed code (round 1 started the `llm.shadow/weights` line), and the load door alone against a plant of `from_kv`'s check (the load kept `llm.shadow/weights`) |
| "An emit pin, `a_shadow_emits_only_in_its_own_family`, needs a fixture that emits; the row adds one or states the half as unpinned" | **pinned at the instance's constructor, not through a guest**: `a_shadow_emits_only_in_its_own_family` (`runtime.rs:1506`) builds the state every WASM install's instance runs in (`install_state` over `state_namespace`, as `install` and `Served::fresh` do) for a shadow and a live install of `text`: the shadow's emit in `comp/text/…` is refused `foreign_kind` and in `comp/text.shadow/…` admitted and received; the live install's the reverse; and the KV likewise. Seen failing first with `state_namespace` planted to return the entry's namespace. **Not built:** an emitting fixture component — none is committed, so no guest's emit is driven end to end; the KV test above drives a guest through the same field (`HostState.namespace`), which the KV imports and `mesh.emit` both read. `host.emit_admission` rev 3 |

**Entry points enumerated** (grep: `confine_key\|confine_kind\|COMPONENT_KV_PREFIX\|COMPONENT_SIGNAL_PREFIX\|HostState::new\|install_state(` over `src/`, `mycelium-core/src/`, `mycelium-wasm-host/src/`, and the `wit/host.wit` imports): the component world imports `kv.get`, `kv.set`, `kv.delete`, `mesh.emit` and `log` only — no subscription — and each maps to `HostState::kv_get`, `kv_set`, `kv_delete` (`confine_key`) and `emit` (`confine_kind`) (`host.rs:293`–`318`), all of which read `HostState.namespace`; in the library that state is built only by `install_state` (`runtime.rs:338`), for the first instance and every replacement, now over `state_namespace`. The blob runtime has no KV or signal API (an `[[activation]]` is matched by `(ns, name)`, and a shadow's name is `{name}.shadow`). **Not changed:** `WasmHost::provision` / `provision_for` and the coop examples build a `HostState` themselves and know no proposal flag (SR8's row); a shadow's loading tier is still advertised as `cap/{node}/{ns}/loading`, an advertisement beside the incumbent's (ER5-F3), not state; the publish routes still accept a `….shadow` line, refused where it would be installed, as the name is (ER4-F2). Upgrade note: `docs/guide/deprecations.md` §237.

<a id="sr7"></a>

#### SR7 · A narrowed trust list re-decides what is hosted *(closed on evidence)*

**State (2026-12-20):** *closed on evidence* (#1056; decided 2026-12-19: option (b), for `require_provenance` and
`require_reviewers` alike). Proposed by SR4.

**The gap.** In a library `Provisioner`, `require_provenance` called again with a publisher removed leaves that
publisher's live installs serving (`a_live_install_is_not_re_decided_when_the_trust_list_changes`), until a probe
failure reinstalls them through provenance. A stem cannot change its list in process and re-decides on restart
(`a_provisioner_started_again_re_decides_against_its_own_trust_list`), so this is the library's alone.
`require_reviewers` has the same shape for a promoted proposal.

**The promise.** This is not D9. D9 is a *publisher's* revocation, an availability decision an operator may not want a
publisher's key to make. A narrowed list is the *node's own operator* changing what the node promises to run; keeping
code the node's own policy no longer admits means its behaviour and its stated policy disagree.

**Key rotation.** A publisher rotating its key is the common reason to call `require_provenance` again, and a narrowing
read at once would withdraw the old key's installs mid-rotation, before the new key's lines arrive. The options:

- **(a) Count, then withdraw:** the next round counts and traces each hosted install its list no longer admits
  (`prov.trust`, `mycelium_artifact_untrusted_live_total`) and withdraws it once a line under a trusted key provides the
  same name, or after a stated grace (a number of rounds); a rotation completes with no gap.
- **(b) Refuse a second `require_provenance` after the first round**, by name, as the stem effectively does (its list is
  fixed for the process): a change of list is a restart, which already re-decides.

*Recommendation:* **(b)**. It makes the library match the stem, needs no grace period to choose, and a restart is
already the re-decision point the audit pinned; (a) adds a policy (the grace) that only an embedder would exercise.

**Fail-first test.** (b): `require_provenance_after_the_first_round_is_refused_by_name` and
`require_reviewers_after_the_first_round_is_refused_by_name` (today each is accepted and the
pin above holds). (a): `a_narrowed_trust_list_withdraws_once_a_trusted_line_provides_the_name` (SR4's pin flips).

**Size:** S. **Decision needed:** (a) or (b).

**Decided 2026-12-19** (the lead, under delegation): **(b)**, for `require_provenance` and `require_reviewers` alike.
*Why:* a node's trust list is a promise fixed for the life of its process, as the stem's already is; a restart is the
re-decision point, which SR4's pins show works. (a) would withdraw installs mid-rotation or need a grace only an
embedder would set. *The refusal's form:* both setters return `()` today; each returns a `#[must_use]` `Result` whose
error names the reason (the list is fixed after the first round), so the caller is told rather than ignored. A call as a
statement still compiles, with the `must_use` warning; the callers in `stem.rs` and the coop `provisioning` example
handle it; a `deprecations.md` § states the change.

**Evidence (2026-12-20), each promise of the decided row beside what delivers it:**

| Promise | Delivered by |
|---|---|
| "(b) Refuse a second `require_provenance` after the first round, by name" | `Provisioner::trust_list_open` (`mycelium-wasm-host/src/provisioner.rs`): refused once `rounds > 0`, which `provision_round` increments as its first act past the shutdown check, so "after the first round" means once a round has run on an open provisioner (a round on a provisioner already shut down runs nothing and closes nothing). Race-free without a lock: both setters and `provision_round` take `&mut self`, so they cannot interleave, and a provisioner shared across threads is shared behind the caller's own lock; no lock added, the lock-order table unchanged. `require_provenance_after_the_first_round_is_refused_by_name`, two attempts each refused, the list unchanged; seen failing first with the check planted out (`a call after the first round: ()`) |
| "for `require_provenance` and `require_reviewers` alike" | both setters call `trust_list_open`; `require_reviewers_after_the_first_round_is_refused_by_name` (the reviewer list unchanged, and `require_provenance` refused on the same provisioner: the first round closes both lists, whichever was set); seen failing first with the check planted out |
| "each returns a `#[must_use]` `Result` whose error names the reason (the list is fixed after the first round)" | `#[must_use]` on both setters, returning `Result<(), TrustListError>`; `TrustListError` is `#[non_exhaustive]`, `Display` + `std::error::Error`, exported from the crate root; `FixedAfterFirstRound { setter }`, `reason()` = `fixed_after_first_round`, the message names the setter and says a change of list is a new `Provisioner` or a restart (asserted in both fail-first tests) |
| "A call as a statement still compiles, with the `must_use` warning" | the `#[must_use]` attribute; every caller in the repository now uses the `Result` (the 23 test calls in `provisioner.rs` made before a round `.expect("before the first round")`), so the crate's `-D warnings` clippy lines are the check that none was left bare. *Not built:* a compile-fail test of the warning itself. `deprecations.md` §238 says that under `-D warnings` a bare call fails to build |
| "the callers in `stem.rs` and the coop `provisioning` example handle it" | `stem.rs`'s two calls map a refusal to `StemError` with `?` (never refused there: both are set before the ticker runs the first round); `examples/coop/src/bin/provisioning.rs` `.expect`s each, set before its loop's first round. No other caller: the grep below finds none in companion crates, SDKs or documentation code blocks |
| "a `deprecations.md` § states the change" | `docs/guide/deprecations.md` §238 (the `Result`, the `must_use` warning and the failed build under `-D warnings`, a change of list is a new `Provisioner`; its row in the index table, *Partly*) |
| "a change of list is a restart, which already re-decides" | `a_provisioner_started_again_re_decides_against_its_own_trust_list`, kept unchanged and passing |
| SR4's pin, which the decision changes | `a_live_install_is_not_re_decided_when_the_trust_list_changes` reworked in the open as `a_trust_list_cannot_be_narrowed_under_a_live_install`: the narrowing call is refused, the list is the one the round ran under, and the install it admits still stands and serves (SR7 adds no withdrawal; option (a) not chosen); seen failing first with the check planted out (the narrowing was accepted) |
| a call before the first round is still accepted | `trust_lists_set_before_the_first_round_are_accepted_and_replaced` (both setters `Ok`, a later call replaces the list) |
| Review round 1, F5: a refused call is not silent (a discarded `Result` on a *first* `require_provenance` after a round leaves the empty list, which accepts any signer; the refusal stays a refusal — an empty list failing closed would be a new policy outside the row) | `trust_list_open` warns naming the setter and ticks `mycelium_artifact_trust_list_refused_total{setter}` (`docs/operations/metrics.md`); `a_refused_trust_list_call_is_counted_by_setter`, seen failing first (no such series before the counter); §238 says a refused first call leaves the empty list accepting any signer |
| Review round 1, F7: "a change of list is a restart" | stated as a new `Provisioner`: dropping one already shuts it down and withdraws what it hosts, so in process with an availability gap while it re-installs, or on restart (§238) |
| Review round 1, F6 (pre-existing, outside the row) | **not pinned:** that a round reads provenance only for new installs, against a host policy attached late (only a node not yet started allows one), has no test |

**Entry points enumerated** (grep: `require_provenance\|require_reviewers` and `trusted_publishers\|trusted_reviewers` over
`mycelium-wasm-host/`, `src/`, `examples/`, the companion crates and `docs/`): the trust lists are written only by the
constructor (empty) and the two setters, both refused after the first round. Three doors that read a trust list and were
not changed, and why: the host policy a stem attaches (`GossipAgent::attach_host_policy`, its `trusted_publishers` read
live by `eligibility`) is write-once and sealed by `start()`, and can only refuse more, never admit what the
provisioner's own list refuses (one attached after a round, which only a node not yet started allows, narrows new
installs only: the residue of this row's gap, on a node that is not yet running); the gateway publish route's list is fixed when its router is built (`gateway.rs`); a
stem's lists are set from `[hosts]` before its first round and its SIGHUP re-reads only egress. Outside the row, with
the same shape and not changed here: `restrict_kinds` called after installs leaves them live (documented on the method).
Upgrade note: `docs/guide/deprecations.md` §238.

<a id="sr8"></a>

#### SR8 · One chooser that checks before it chooses, for every hand-wired install *(closed on evidence)*

**State (2026-12-20):** *closed on evidence* (#1057; decided 2026-12-19, both as recommended); proposed by SR4, widened
in review round 1 (M1).

**The gap.** Two doors outside the `Provisioner` choose a catalogue line and install it without its checks:

- `WasmHost::provision_for` (`mycelium-wasm-host/src/host.rs:685`) instantiates what `resolve_best` picks, with no
  provenance, acceptance or eligibility check
  (`provision_for_instantiates_an_unsigned_unaccepted_proposal_with_no_check`). No code calls it outside
  `tests/e2e.rs`; `mycelium-wasm-host/README.md` documents it.
- **The hand-wired install the operator documents**: `docs/operations/artifacts.md:374`–`389` and the coop examples
  `catalog.rs:137`–`147` (and its late joiner's, `:239`–`268`), `catalog_viz.rs:315`–`342` and `mcp_toolgrowth.rs:160`–`186` call `resolve_best(&filter)`,
  then `verify_provenance` on that one entry, then `WasmHost::provision`. That **chooses, then checks** — #736's defect,
  fixed in the presence pass: any member's unsigned line with a smaller `size_bytes` is the one chosen, so the guide's
  `assert!` panics and `mcp_toolgrowth`'s loop retries the same choice for ever. A trusted **proposal** goes live, not
  into the shadow lane, and no eligibility is read. (From code reading; not run.)

`InstallableCatalog::resolve_best` is the public chooser both use, and it chooses before anything is checked.

**The promise.** The library offers one way to choose a catalogue line, and it checks before it chooses: for example
`InstallableCatalog::resolve_trusted(filter, trusted, reviewers)`, which keeps only lines whose provenance verifies and
which are loadable (not an unaccepted proposal), then picks the cheapest; the guide and the three examples use it.
`provision_for` is deprecated, pointing at `Provisioner` and `resolve_trusted`.

**Fail-first tests.** `resolve_trusted_never_returns_an_unsigned_or_unaccepted_line_even_when_cheaper` (a smaller
unsigned line and an unaccepted proposal beside a trusted line: only the trusted line); a coop-example check that a
gossiped smaller unsigned line does not stall the install; the deprecation's own check for `provision_for`.

**Size:** S. **Decisions needed:** (1) deprecate `provision_for` or give it `trusted` and `reviewers` parameters;
(2) whether `resolve_best` is deprecated beside the new chooser. *Recommendation:* (1) deprecate on the 2.x line
pointing at `Provisioner` (as post-360 row J deprecated unused API), removal at 3.0; (2) keep `resolve_best` (the
provisioner's own ranking reads it after its checks), with its doc saying it checks nothing and pointing at
`resolve_trusted`.

**Decided 2026-12-19** (the lead, under delegation): both as recommended — `resolve_trusted` added and the guide and
the three examples moved onto it; `provision_for` deprecated on 2.x, removed at 3.0; `resolve_best` kept, documented
as checking nothing. *Why:* the node promises to run only what its trust list admits; a chooser that picks before it
checks lets any member's decoy decide what the node is offered, and so whether it installs at all.

**Evidence (2026-12-20), each promise of the decided row beside what delivers it:**

| Promise | Delivered by |
|---|---|
| "The library offers one way to choose a catalogue line, and it checks before it chooses: … `InstallableCatalog::resolve_trusted(filter, trusted, reviewers)`" | `InstallableCatalog::resolve_trusted` (`mycelium-wasm-host/src/catalog.rs`): a filter over the matching lines, then the ranking; the signature as written |
| "keeps only lines whose provenance verifies" | `InstallableEntry::verify_provenance(trusted)`, the predicate the `Provisioner`'s `provenance_ok` reads — not a second copy. One difference, stated in the doc and in §239: an empty `trusted` chooses nothing, where a provisioner with no `require_provenance` installs any line; a caller that means to take unsigned lines has `resolve_best`, which says it checks nothing |
| "and which are loadable (not an unaccepted proposal)" | `InstallableEntry::is_loadable(reviewers)`, the predicate `Provisioner::loadable` reads. An unaccepted proposal is never chosen: a provisioner would load it into its shadow lane, which a hand-wired install does not have |
| "then picks the cheapest" | `cheapest`, one private ranking (`size_bytes`, then `est_install_secs`) that `resolve_best` now also calls, so those two cannot rank differently. The provisioner's presence pass does not call either: it sorts its checked candidates by the same key in its own `sort_by_key` (`provisioner.rs`, unchanged), so the three agree, ties too: on a tie in both keys `min_by_key` returns the first line and the stable sort keeps catalogue order |
| eligibility (the brief's question, decided here) | **The node-independent part is read; the node-dependent part is not.** The provisioner refuses a `.shadow` name or namespace first, before anything else (`provision_round`), and a substrate namespace or plumbing mark first within eligibility (`is_reserved_for_the_substrate`, SR9), for every node and every publisher; `resolve_trusted` excludes the same lines through the same three predicates (`names_the_shadow_lane`, `in_a_shadow_namespace`, `is_reserved_for_the_substrate`), so it never offers a hand-wired install a line every provisioner refuses. Because it is a filter, the order of the checks cannot change its answer. The rest of eligibility — a declared kind, a runtime for it, the install budget, resource headroom, the memory cap — is a property of the node, which a catalogue has no view of; the doc says so and that a hand-wired caller narrows the catalogue to its kind before choosing. Review round 1, L4: the guide's snippet and the demos' helper now do (`trusted_line` takes the kind and chooses among the lines of that kind only; the guide narrows the catalogue to `ArtifactKind::WasmComponent` before `resolve_trusted`), since a cheaper *trusted* line of another kind would otherwise be chosen and fail to instantiate every time — `a_gossiped_smaller_unsigned_line_does_not_stall_the_install` extended with a cheaper trusted blob line, seen failing first with the helper not reading the kind (the blob line was returned) |
| "`resolve_trusted_never_returns_an_unsigned_or_unaccepted_line_even_when_cheaper` (a smaller unsigned line and an unaccepted proposal beside a trusted line: only the trusted line)" | that test (`catalog.rs`, `d20_tests`): beside a trusted line of 1 000 bytes, an unsigned line, a stranger's, a trusted unaccepted proposal, a proposal accepted by a stranger and a tampered trusted line, each of 1–2 bytes; `resolve_best` returns a decoy, `resolve_trusted` the trusted line; an accepted proposal is chosen only when its reviewer is listed; an empty trust list chooses nothing; a signed `.shadow` name, `.shadow` namespace, `schedule/…` and `x.curator` line is never chosen. Seen failing first with `resolve_trusted` planted as `resolve_best` (the unsigned 1-byte line was returned) |
| "the guide and the three examples use it" | `docs/operations/artifacts.md` § How another node installs it (`resolve_trusted`, then a paragraph on why checking first matters); the three demos through one helper, `coop::install::trusted_line` (`examples/coop/src/lib.rs`, behind `wasm`): `catalog.rs` phase 1 **and its late joiner** (phase 6, which re-resolved with `resolve_best`), `catalog_viz.rs`'s installer (its late joiner reuses the installer's entry and chooses nothing) and `mcp_toolgrowth.rs`'s demand loop |
| "a coop-example check that a gossiped smaller unsigned line does not stall the install" | `a_gossiped_smaller_unsigned_line_does_not_stall_the_install` (`examples/coop/src/lib.rs`): a signed line, then a 1-byte unsigned line, published to a gossip KV; `resolve_best` returns the decoy and the helper the signed line. Seen failing first with the helper planted as the demos' old choose-then-check (`None`: the install would wait for ever). A unit test of the shared helper, not a run of the demo binaries. CI had no step running the coop lib's tests; one is added to `coop-smoke` (`cargo test -p mycelium-coop-examples --features wasm --lib`) |
| "`provision_for` is deprecated, pointing at `Provisioner` and `resolve_trusted`" (decision (1): "on the 2.x line …, removal at 3.0") | `#[deprecated(since = "2.44.0", note = …)]` on `WasmHost::provision_for` (`host.rs`): the note names `Provisioner`, `resolve_trusted` then `WasmHost::provision`, §239 and removal at 3.0.0; the doc says the same. `since` is the next MINOR (2.43.0 is the last release), the form post-360 row J's and §40's entries took. `tests/e2e.rs`'s caller and SR4's pin in `host.rs` carry `#[allow(deprecated)]` with the reason; `mycelium-wasm-host/README.md` updated |
| "the deprecation's own check for `provision_for`" | a `compile_fail` doctest on `provision_for` under `#![deny(deprecated)]`, and its twin with `#[allow(deprecated)]` that builds, so the error is the deprecation (the `config.rs` twin pattern). Seen failing first with the attribute planted out (`Test compiled successfully, but it's marked compile_fail`) |
| decision (2): "keep `resolve_best` …, with its doc saying it checks nothing and pointing at `resolve_trusted`" | `resolve_best`'s doc: **it checks nothing**, why (hints outside the signature, any member gossips), use `resolve_trusted` or a `Provisioner` to install, and what it is for |
| carry-over (the brief): `docs/design/artifact-library.md` said the runtime calls `provision_for` | corrected in place, dated: `WasmComponentRuntime` fetches, verifies, `compile`s and `instantiate_compiled`s itself (`runtime.rs`) |
| an upgrade note | `docs/guide/deprecations.md` §239 and its index row; the count of entries carrying `#[deprecated]` updated (six: 1, 3, 37, 40, 59 and 239 — review round 1, L1: §59's `PolicyViolation::ApprovalTimedOut` was missing from the base's count; `git grep -n "#\[deprecated"` finds no other) |
| *Not built* | a `Provisioner`-level shadow lane for a hand-wired install (an unaccepted proposal is simply not chosen); a chooser that reads node eligibility (it needs a node: that is the `Provisioner`). **A limit, not closed here:** a validly signed line its publisher has withdrawn still verifies, any member can gossip it again with a smaller `size_bytes` (a hint outside the signature), and `resolve_trusted` may choose it — a `Provisioner` shares this; it is CR7 item 3's residual, said in `resolve_trusted`'s doc |

**Entry points enumerated** (grep: `git grep -n "resolve_best\|provision_for\|\.provision(\|WasmHost::provision"` over
the whole repository — `src/`, `mycelium-*/`, `examples/`, `docs/` code blocks, the SDKs and `README`s; no hit in
`mycelium-py/`, `mycelium-ts/` or any other SDK). **Moved onto `resolve_trusted`:** the operations guide; the coop
`catalog` (installer and late joiner), `catalog_viz` (installer) and `mcp_toolgrowth`. **Deprecated:** `provision_for`;
its callers are `tests/e2e.rs` and SR4's pin in `host.rs` (both `#[allow(deprecated)]`, with the reason), and the README
and design record that named it. **Left on `resolve_best`, and why:** `model_deploy` and `reheal_deploy` (a wait until
both lines have gossiped in, then a `Provisioner` installs: a presence check, no choice); `librarian.rs`'s tests and
`tests/gateway.rs` (presence checks, and one test over a catalogue only its own publisher wrote, which then verifies
provenance). The provisioner never called `resolve_best`: it ranks its checked candidates by the same key in its own sort. **`WasmHost::provision` callers left as they are:** each
takes an artifact id, not a choice — the three demos now pass it the id `resolve_trusted` chose, `catalog_viz`'s late
joiner the installer's, `tests/e2e.rs` and `host.rs`'s tests ids they inserted. **A second grep** (review round 1, L3):
`git grep -n "verify_provenance(" -- docs examples` for a check made after another chooser's pick. Moved: the
operations guide's § Trust & provenance, which taught `entry.verify_provenance(&[trusted_pubkey])` as an installer's
check (now `resolve_trusted`, and why a check after the pick is not enough). Left, and why: `catalog.rs`'s three
`assert!`s and `catalog_viz.rs`'s two calls read the line `trusted_line` already chose (a demonstration that it
verifies, and the viz's display frame), not a choice. Upgrade note: `docs/guide/deprecations.md` §239.

<a id="sr9"></a>

#### SR9 · Substrate namespaces closed at eligibility, for every publisher *(closed on evidence)*

**State (2026-12-19):** *closed on evidence* (#1051; decided 2026-12-19: the five namespaces in one constant, at
eligibility only — the advertise doors unchanged, since the substrate advertises in these namespaces itself). Proposed
by SR4 (split out of SR5 in review round 1, L5).

**The gap.** Namespaces the substrate gives a meaning are closed unevenly. `llm-meta` is refused at eligibility
(`provisioner.rs:771`). `schedule` is refused only when advertised (`capability_handle.rs:99`), so a line providing it
installs and serves `cap.invoke/schedule/…` unadvertised
(`a_line_in_a_namespace_closed_only_at_advertise_installs_and_serves_unadvertised`). `locality/self` is refused only at
advertise (`capability_name_problem`, `src/capability.rs:521`); other `locality/…` names, `prov-shed/…` (the shed
marks, `provisioner.rs:1740`) and `artifact/…` (the librarian's ad, `librarian.rs:27`) are not refused at all.

**The promise.** The node does not let any catalogue line speak in a namespace the substrate reads as its own: each is
refused at eligibility (`reserved_namespace`), counted and traced, whoever signed it, as `llm-meta` is.

**Fail-first test.** `a_substrate_namespace_is_refused_at_eligibility` over `schedule`, `prov-shed`, `artifact`,
`locality` (today `schedule/…` installs: SR4's pin flips).

**Size:** S. **Decision needed:** the list. *Recommendation:* the four above plus `llm-meta`, kept in one constant
beside `reserved_capability_namespace`, so a later reserved namespace is added in one place.

**Decided 2026-12-19** (the lead, under delegation): the five — `llm-meta`, `schedule`, `prov-shed`, `artifact`,
`locality` — in one constant, read **at eligibility only**: the advertise-time refusal
(`reserved_capability_namespace`, `capability_handle.rs:99`) is unchanged, since the substrate advertises in these
namespaces itself (the librarian's `artifact/librarian`, the provisioner's `prov-shed` marks, `mycelium-reason`'s
`llm-meta` ads). No catalogue line in `examples/`, `docs/` or the tests provides one today, apart from SR4's `schedule`
pin, which flips. *Why:* each of these namespaces holds a node's promise about itself, written by its own loop (the
librarian, the provisioner, the model server, the schedule loop); a catalogue line there would have a publisher make
that promise for the installing node, whoever signed it.

**Evidence (2026-12-19), each promise beside what delivers it:**

| Promise | Delivered by |
|---|---|
| "the four above plus `llm-meta`, kept in one constant beside `reserved_capability_namespace`" | `SUBSTRATE_NAMESPACES` and `is_substrate_namespace` in `src/capability.rs`, beside `reserved_capability_namespace`; the list pinned by `the_substrate_namespaces_are_the_decided_five` (and tied to `schedule::CANDIDATE_NS`, `SHED_NS`, `LIBRARIAN_NS` there and in the fail-first test) |
| "each is refused at eligibility (`reserved_namespace`)" | `Provisioner::eligibility` (`mycelium-wasm-host/src/provisioner.rs`) reads `is_substrate_namespace` first; `llm-meta`'s own refusal now reads the same list. Eligibility is the one check on the demand pass, the shadow lane (`!loadable` branch) and the presence pass (`eligible_traced`) |
| "counted and traced … as `llm-meta` is" | the same `ineligible` counter, `mycelium_artifact_ineligible_skips_total{reason="reserved_namespace"}`, a warn log, and the `prov.eligible` Refusal record; the test asserts two counts and two `prov.eligible`/`reserved_namespace` records per namespace (demand and presence pass) |
| "whoever signed it" | the test's lines are signed by a publisher the provisioner trusts (`require_provenance`); the control line from the same publisher, same bytes, in `text`, installs |
| "`a_substrate_namespace_is_refused_at_eligibility` over `schedule`, `prov-shed`, `artifact`, `locality`" (and `llm-meta`) | that test; seen failing first on the unfixed eligibility (the `schedule` line was `Ok(())`) |
| "SR4's pin flips" | renamed in the open to `a_line_in_a_namespace_closed_at_advertise_is_refused_at_eligibility_and_never_served`: the `schedule` line is refused, nothing reserved or live, nothing advertised, and a direct call on `cap.invoke/schedule/nightly` errors (no serve loop; L3); seen failing first on the unfixed code |
| **Widened in review round 1, M1** (the lead, under delegation): "a catalogue line can still claim a role the fleet elects or a plumbing mark … Each such mark is a node's promise about its own role, written by its own loop; a publisher's line must not make it for the installing node" — refused `reserved_namespace`, counted and traced | `is_plumbing_capability` in `src/capability.rs`, exactly what `is_infrastructure_capability` (`src/agent/a2a.rs`) held, which now calls it (the card unchanged); `is_reserved_for_the_substrate` = substrate namespace or plumbing mark, read by `Provisioner::eligibility`; `a_line_claiming_a_plumbing_mark_is_refused_at_eligibility` over `tuple/orders.primary`, `blackboard/x.curator`, `text/loading`, `reason/blob-cache` (two counts, two `prov.eligible` records each), seen failing first against the namespace-only check |
| L1: "Skip lines refused by the same substrate/plumbing predicate when building `wanted`, with a test" | `stageable` in `mycelium-wasm-host/src/stem.rs` (the mesh staging's filter: a declared kind and not `is_reserved_for_the_substrate`); `a_stem_stages_no_line_the_provisioner_refuses_by_name`, seen failing first against the kind-only filter |
| eligibility only, the advertise doors unchanged (the decision) | `reserved_capability_namespace` does not read the list; the fail-first test's last part advertises the librarian's `artifact/librarian`, a `prov-shed` mark and an `llm-meta` ad through `advertise_capability` and resolves each |

The plumbing list is the A2A card's, moved, not a new one: no shipped example, fixture, doc or companion publishes a
catalogue line whose name ends `.primary`, `.secondary`, `.candidate` or `.curator` or is `loading`, `installable`,
`librarian` or `blob-cache` (the hits are unit-file advertisements and the examples' election rings, not catalogue
lines). Rule `prov.eligible` moves to **rev 6** (`mycelium-wasm-host/src/rules.rs`; the catalogue regenerated). Upgrade note:
`docs/guide/deprecations.md` §235.

**Entry points enumerated** (grep: `eligibility(`, `provision\b`/`provision_for`, `from_kv`, `publish_installable`,
`reserved_capability_namespace`, `capability_name_problem`, `.route(` over `src/` and `mycelium-wasm-host/src/`):
both provisioning passes and the shadow lane read the list through `eligibility`. Not changed, by decision or because
eligibility already covers them: the advertise doors (`advertise_capability`, `capability/advertise`, `units/declare`,
the unit-file loader — the substrate advertises here itself); `capability_name_problem` (a key-shape check for every
door); `InstallableCatalog::from_kv` (a refusal there would never reach `prov.eligible`, so it would be neither counted
nor traced as the promise requires); the gateway's `POST /gateway/artifacts/publish` (*a* door, not *the* door — a
peer writes `installable/` through Layer I, so the provisioner is the check that holds; a refusal there would be a
convenience, not a guarantee); an install's own fetch (`stage_artifact` through `MeshArtifactSource`: bytes by artifact id, for an install that already passed eligibility). A stem's mesh **pre-staging** did not follow eligibility — it pulled every line of a declared kind (`stem.rs`, `try_stage`) — and now skips the same lines (`stageable`, L1);
`WasmHost::provision` / `provision_for` (a library call that checks nothing — SR8's row); a line installed before the
change stays live until a restart (SR7's row).

<a id="sr10"></a>

#### SR10 · An installed tool registers only into a vacant name *(closed on evidence)*

**State (2026-12-19):** *closed on evidence* (built 2026-12-19 in #1052, decided 2026-12-19 as recommended; evidence below);
proposed by SR4 in review round 1 (M2).

**The gap.** A `tool/{name}` install's bridge registers with `register_mcp_tool_unstoppable`
(`mycelium-wasm-host/src/runtime.rs:861`) without condition, and the newest registration of a name serves it (ER10,
`src/agent/mcp.rs:211`). So a trusted publisher's `tool/x`, installed on demand, takes `x` over from the operator's
declared `[[mcp_bridge]]` tool or the application's native one
(`an_installed_tool_takes_over_a_name_the_node_already_serves`). A gateway-hosted tool (`register_gateway_hosted`,
`src/agent/mcp_handle.rs:183`) and a declared bridge (`connect_bridged`, `:304`) already register only into a vacant
name. Kept out of SR5: a publisher rightly bound to `tool` still takes a name the node already serves.

**The promise.** The node's own registrations — the operator's declared bridge, the application's native tools — are
promises the node made to its MCP callers before any install; an installed tool does not replace them. It registers
only into a vacant name (`register_written_vacant`, as the two other doors do); a name held by a registration that is
not the catalogue's is refused, counted (`mycelium_artifact_tool_name_held_total`) and traced, and the install serves
`cap.invoke/tool/{name}` only.

**Fail-first test.** `an_installed_tool_does_not_take_a_name_the_node_already_serves`: the operator's `x`, then an
install of `tool/x`; `x` still answers as the operator's (SR4's pin flips).

**Evidence (closed 2026-12-19).** Each promise beside what delivers it:

- *"It registers only into a vacant name (`register_written_vacant`, as the two other doors do)"* —
  `WasmInstalled::start_serving` (`mycelium-wasm-host/src/runtime.rs`) calls the new
  `McpHandle::register_mcp_tool_unstoppable_vacant` (`src/agent/mcp_handle.rs`), which goes through `register_tool_as`
  with a vacancy list, the path `register_gateway_hosted` takes: `HeldKey::register_written_vacant_as` (in
  `mycelium-core/src/kv_persist.rs`), the check and the registration under one hold of the registrations' lock (no
  TOCTOU). Tests: `an_installed_tool_does_not_take_a_name_the_node_already_serves` (`provisioner.rs`; SR4's pin
  `an_installed_tool_takes_over_a_name_the_node_already_serves`, rewritten in the open); the root API's
  `a_vacant_registration_takes_a_vacant_name_and_is_refused_a_held_one`,
  `a_vacant_registrations_own_ids_are_excepted_then_pruned_and_pushed`,
  `a_vacant_registration_too_large_to_write_is_not_written` (`src/agent/mcp.rs`).
- *"a name held by a registration that is not the catalogue's is refused"* — the same provisioner test: `tools/call
  calculate` still answers as the native tool after `tool/calculate` goes live.
- *"counted (`mycelium_artifact_tool_name_held_total`) and traced"* — the counter, a `tracing::warn!` and a decision
  record, `prov.activation` (rev 4) refused `tool_name_held` under the install's token, in `start_serving`'s refusal arm;
  test `an_installed_tools_refused_bridge_is_counted` (`runtime.rs`), which also shows the refused install's retirement
  withdraws nothing. The counter is in `docs/operations/metrics.md`; the reason in the rule catalogue.
- *"the install serves `cap.invoke/tool/{name}` only"* — both tests call the install's own kind and are answered.
- *Decided in building, not in the row:* **the catalogue's own registration is not "held"**. The runtime keeps the ids
  its bridge took per name (`BridgedTools`, lock-order row 89), shared across a provisioner's WASM runtimes. **"Own" is by
  name, per provisioner**: any catalogue line providing `tool/x` counts as the same tool, which matches one build per
  name (ER4). The ids are the vacancy list's exceptions, so a reinstall after a failed probe, or an upgrade overlapping a
  predecessor still withdrawing, still bridges: `a_reinstalled_tool_still_bridges_its_name` and
  `a_second_install_of_a_tool_survives_the_first_ones_retirement` (`runtime.rs`, deterministic). An id is forgotten once
  its registration is withdrawn (a hook the tool loop runs after its withdrawal), and a name's entry with its last id,
  so the record does not grow (the second test). (A shadow is never bridged, `runtime.rs` `bridge_tool`, so a
  promotion is a first install of the name.) **A refused install withdraws nothing** (`_mcp_tool` stays `None`). A name
  registered natively *after* the install is still the newest and serves (ER10, unchanged).
- *Decided by the lead in review round 1 (M2):* **the operator's declaration outranks a catalogue install, whichever
  registered first.** A declared bridge connects asynchronously at `start()` and withdraws its tools on a failed probe,
  so an install could take `x` in that gap and lock the operator out. An installed tool's registration is therefore
  *yielding* (`kv_persist::Vacancy::Yielding`, marked on the registration record under the registrations' lock), and a
  declared bridge's vacancy check (`connect_bridged` with `declared`, `Vacancy::OverYielding`) treats it as vacant and
  registers over it; newest-wins then serves the operator's tool. The displacement is counted (`/stats`
  `names_displaced`, `mycelium_mcp_bridge_names_displaced_total{bridge}`) and logged. The install keeps serving
  `cap.invoke/tool/x`, its later withdrawal removes only its own id, and a later reinstall is refused because the
  declared bridge holds the name. Native and gateway-hosted registrations are unchanged. Test:
  `a_declared_bridge_takes_a_name_from_an_installed_tool_that_got_there_first` (`src/agent/mcp_declared_tests.rs`).
- Seen failing first:
  - with the vacancy check planted out (an unconditional registration), the provisioner test saw the installed
    component answer `calculate`, and the counter test counted nothing;
  - with the trace record planted out, the counter test found no `tool_name_held` record;
  - with the catalogue's ids planted out (`own.clear()`), both runtime overlap tests saw the second bridge refused;
  - with the forgetting planted out, the record kept both ids;
  - with the declared bridge's check planted back to `Plain`, the M2 test saw no displacement.

  Upgrade note: `deprecations.md` §236.

**Size:** S. **Decision needed:** whether a refused bridge still installs (serving only its `cap.invoke` kind) or the
install is refused. *Recommendation:* install and serve the kind, refuse the bridge; the install's own kind is decided at
the provider door, and the refusal is visible.

**Decided 2026-12-19** (the lead, under delegation): as recommended. *Why:* the node's earlier registrations are its
promises to its MCP callers and stand; the install keeps its own promise, the `cap.invoke` kind, which the provider
door decides. *Two points for the build:* "held" means held by a registration that is not this catalogue tool's own,
so a reinstall, an upgrade or a promotion from the shadow lane of the same `tool/x` still bridges (the `own` path the
gateway-hosted door uses, `register_tool_as(…, Some(own), …)`, `src/agent/mcp_handle.rs:200`, `:240`), and a
withdrawal removes only a name the install took; the wasm host is another crate, so it needs a public vacant-only
`McpHandle` method, which changes the MCP feature's page and registry entry (rule 5).

**SR4's exit (met):** the table complete over the scope, each cell cited; each gap a proposed row (SR5–SR10) or a sentence
naming the row that holds it (CR7 items 1–4, D9, CR4); the audit's PR reviewed independently.

**Does not:** fix anything; re-plan CR7.

**Size:** S–M.

## 3 · Sequence

SR4 first: it is buildable and its findings may add rows. (Closed 2026-12-19; it added SR5–SR10, decided
2026-12-19 and built in this order: SR9, SR10, SR6, SR7, SR8 — each small and independent — then SR5, beside CR7, since
CR7's rollback sequence and SR5's binding meet at one check; all six are closed on evidence. SR5 was built ahead of CR7,
which stays *after wave 1b*: SR5 narrows each name to one bound key, so CR7's per-(publisher, name) sequence will be
compared within that key.) SR2 can follow at any time, because it changes no behaviour.
SR1 and SR3 were decided by the maintainer on 2026-12-18 and are closed on evidence (2026-12-18 and 2026-12-19); each is a MINOR, and they carry §233 and §234.
SR1 is built before CR6, which builds on its route table afterwards.
