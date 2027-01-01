## [2027-01-01] ingest | the companions' acceptance tests and upgrade order

- `tests/stores.rs` of both crates: three nodes stopped and started in turn under work. Order of an upgrade:
  [companions](../../../operations/companions.md), *Upgrading from 2.x*.
- `examples/companions_node.rs` serves a tuple space and a blackboard behind one gateway, and the live suites of both SDKs run against it in CI. Their
  clients had only been tested against answers that the tests themselves wrote.
