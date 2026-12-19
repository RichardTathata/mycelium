## [2026-12-19] ingest | SR2: URL normalisation and authorisation agree on the gateway

- **A property test over the assembled router**, in process (`src/agent/http/route_normalisation_tests.rs`):
  `build_gateway` with the routes a `GossipAgent` collected, called through `tower_service::Service`; each route's
  canonical URL against a mutated spelling, under no bearer, a bearer lacking the scope (`compliance`) and one
  holding it. The fixed table runs every form at every position on every route. Failing cases are kept in
  `proptest-regressions/agent/http/route_normalisation_tests.txt`.
- **Run, not inferred:** axum's matcher does not normalise. Every listed spelling of a literal segment resolves to
  no route (404); a spelling inside a parameter or under `/consensus/{*slot}` reaches the same route under the same
  decision. No gate decides authorisation on the raw path since SR1; `cors_reads` reads it only to add CORS headers,
  which can only be stricter. The gate enumeration is in the plan row's closure.
- **Harness lore:** stamp the route with an outer `Router::layer`, not `route_layer`: `route_layer` panics on a
  router with no routes, which a wrapping fault produces. Wrapping the gateway's router inside another router's
  catch-all *route* shadowed the inner `MatchedPath` (seen while building the plant: the declared tables missed).
  Without the plant, `route_policy_gate` would then fall through to `gateway_auth` and `required_scope`'s `admin`:
  fail-closed, with every public route answering 401 (read from the code, not run).
- Pages touched: `dev/security.md` (one sentence), `docs/operations/rbac.md`, the plan row's closure.
