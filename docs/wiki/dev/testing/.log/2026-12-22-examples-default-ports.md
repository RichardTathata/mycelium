## [2026-12-22] ingest | Examples bound fixed defaults inside the ephemeral range (#1092)

PR #1075's CI (run 50853947656, attempt 3, the Test job) failed `cargo run --example identity_one_record` with
`AddrInUse` on 127.0.0.1:57500; attempts 1 and 2 of the same head passed, and the PR does not touch the example.

- **Cause:** with `PORT` unset the example bound 57500 and 57501, inside Linux's ephemeral range (32768–60999). The
  Test job runs it after the lib suites, whose outbound connections draw source ports from that range, so a live or
  TIME_WAIT socket can already hold the port. #897 moved the tests' allocator below the floor; these defaults stayed.
- **Siblings:** `coordination_integrity` (57310), `auditor_questions` (57700), `mcp_tool_authority` (57800, 57801),
  `a2a_skill_authority` (57840, 57841), `composed_commit` (57900, 57901), all run by the same job.
- **Fix:** unset, each port is `tests/support/ports.rs`'s `alloc_port`, called once per port; `PORT` still pins the
  port and the next one up.
- **Fail-first:** with a listener on each old default, all six old examples panicked `AddrInUse` at start; the fixed
  six exited 0 with the same listeners held (and with 57501 held too).
- **Left as they are:** ports that are documented addresses: `stem_driver`'s 57000 (the stem suite's units bootstrap
  to `-r 172.40.0.x:57000`, one container each), `confined_fleet_node`, `three_node_demo` and `chat`'s peer lists,
  `federation_node`'s one-shot CA issuer (57999, its own `pki-*` container), `llm_agent`'s 56000..56005 and the
  browser demos' URLs. No CI step runs them on a shared host.
- **Gate (review round 1):** `scripts/check-port-release.py` R8 refuses a literal in 32768..60999 used as a port
  (`unwrap_or(N)` on a port line, `const …PORT…: u16 = N`, a `…port…` name given N) in any `.rs` under an
  `examples/` directory; the kept ones are baselined with their reasons. It named the six on `main` and found
  `federation_node` and `llm_agent`, which the first greps missed. Fail-first: its self-test fails with R8 planted off
  (the four R8 plants not named), and the gate fails on `main`'s tree, naming `identity_one_record.rs:54`.

Pages: `dev/testing/testing.md` (§ Ports, *The same holds for an example's default port*).
