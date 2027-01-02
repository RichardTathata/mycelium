## [2027-01-02] ingest | two stores with clocks far apart cannot hand over on nodes with an HTTP port

Ingested into [item-ledger-roles](../companions/item-ledger-roles.md).

The tests for a store that is ahead ran on nodes without an HTTP port. A companion's gateway gives its node one, and such a node dates every call it makes, so the other
store refuses the handover by its date. Measured with an hour between the clocks, with and without `[tls]`. Nothing was built against it, and the page for operators says it;
the tests `stores_an_hour_apart_*` hold what the page says, and `two_that_both_served_*` that the two become one once the clock is right.

What to take from it: a test of two nodes has the configuration that the feature ships in, or its name says which one it leaves out.
