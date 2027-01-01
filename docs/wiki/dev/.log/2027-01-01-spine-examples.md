# 2027-01-01: the journey's spine examples, second part

- `fridge_board`, `two_doors` (in place of `mcp_tool_authority` and `a2a_skill_authority`), `authority_drain` told anew,
  `foodbank_federation` (in place of `federated_domains`), `replay_a_bundle` told anew. Each asserts what its page says and
  has an output block that CI compares with the run ([examples](../examples.md)).
- **A demonstration that asserts a time fails on a stalled runner.** `authority_drain` waits for the confirmed stop and
  prints the time beside the bound. The bound's arithmetic is tested where it is computed.
- **A merged example can take a test away.** The old A2A program ran in a build without `compliance`, where no token is
  checked; the one that replaced it did not. `src/agent/http/a2a_rule_tests.rs` holds that now.
