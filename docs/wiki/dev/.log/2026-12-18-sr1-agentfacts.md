## [2026-12-18] ingest | SR1 PR 3: mycelium-agentfacts declares its routes public

- `mycelium-agentfacts` hands its two routes to the gateway through `DeclaredRoutes::public`, each with its reason:
  `/.well-known/agent-facts.json` and `/.well-known/agent-facts/domain.json`, both whole paths (SR1 refuses a parameter
  under `/.well-known/`). It has no gated route. `mount_agent_facts` calls `with_declared_routes`;
  `agent_facts_routes` returns the `DeclaredRoutes`; `agent_facts_router` (a plain `axum::Router`, which SR1 gates) is
  removed, so a caller of it is named by the compiler instead of silently answering `401` (`deprecations.md` §233).
- The lesson for a companion that publishes a route to callers with no Mycelium credential: under SR1 it returns
  `DeclaredRoutes`, never a bare `axum::Router`. A router merged with `with_http_routes` is gated, and the only way to
  learn that at run time is a `401` on a credentialed gateway — which a test without `gateway_auth_token` never sees.
  The fail-first test sets the token (`on_a_credentialed_gateway_each_public_route_answers_without_a_bearer`).
- The release blocker `SR1_AGENTFACTS_UNDECLARED` is gone from `scripts/check-release-blockers.sh`, with its self-test
  cases and the copy of the tree the self-test read instead of the repository while the gap was open.

Code: `mycelium-agentfacts/src/http.rs`. Docs: `docs/features/agentfacts.md`, `docs/guide/17-federation.md`.
