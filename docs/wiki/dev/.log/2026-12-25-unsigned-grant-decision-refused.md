## [2026-12-25] ingest | an unsigned grant decision is refused

§9 O6's refusal (#1068, PR 3): both decision routes refuse a body without `signed`, whichever scope the bearer holds.
Two consequences to remember: a supervisor known only through OIDC cannot decide without a consent certificate, and every
issue now meets the start fence, so a gateway without `[persistence]` refuses another node's request for the drift bound
after each start. Tests that drive the routes sign through `src/agent/grant_signer_tests.rs`: one certificate per
principal and fleet CA, since a newer one supersedes the key at every gateway of the fleet. Pages: `security.md`,
`docs/features/grants.md`, `deprecations.md` §259.
