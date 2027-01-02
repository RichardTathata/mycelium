## [2027-01-01] ingest | an entry stamped far ahead is not applied

- Measured before: a node whose clock was a year ahead for 12 s lost its own keys for a year at every node, its capability among them, and a restart did not help.
  Writing one stamp above the old one heals only what is judged by its value: `cap/`, `req/` and `gcap/` are judged by the stamp itself.
- The rule and why it is two bounds: [runtime-invariants](../architecture/runtime-invariants.md). Dated again at the start, not dropped.
- **A side door that the first version had:** the first snapshot merges the log from before the start, so the old stamps came back at the second restart.
