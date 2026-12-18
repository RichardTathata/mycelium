## [2026-12-18] ingest | SR1: every gateway route closed unless declared public (#1038, #1039)

- **The merged-router gate is default-closed and decides on `MatchedPath`** (`route_policy_gate`,
  `src/agent/http/mod.rs`). A route answers without a bearer only when a `DeclaredRoutes` table declares it public;
  everything merged with `with_http_routes` goes through `gateway_auth`. The library's root routes, A2A and the
  federation edge are registered with their policies, and the public set is derived from those tables
  (`PUBLIC_PATHS` is gone). `deprecations.md` §233.
- **Three axum behaviours the design has to hold against** (#1038's review):
  - `route_layer` does not reach a router's fallback, so a merged router is gated with `.layer`. The library router
    is merged *into* it: on two default fallbacks `merge` keeps the argument's, so an unknown path stays the
    library's ungated 404.
  - Two routers with one path and method panic on merge. The router is assembled inside `start()` and the panic is
    `start()`'s error, as `prepare_gateway` does for bind and TLS.
  - A route table cannot hold methods (`MethodRouter` hides them), so each router carries its own table under its
    own layer. Another router's method on a declared path is gated.
- **A public path is literal where it matters:** no wildcard, no parameter in its first segment, none under
  `/.well-known/`, and nothing under `/gateway/` or `/federation/`.
- **`gw.extra_routes_auth`** is a guarantee (was DOC-ONLY). `secure-single-domain` rev 6 (21 ids) and
  `secure-multi-domain` rev 2 (28) require it.
- **Open at this entry:** `mycelium-agentfacts`' two routes answer 401 on a credentialed gateway until SR1's agentfacts PR
  (#1042) declares them. `scripts/check-release-blockers.sh --release` refuses a release meanwhile (`SR1_AGENTFACTS_UNDECLARED`).
