## [2027-01-01] ingest | a store whose clock is ahead leaves the role to another

Ingested into [item-ledger-roles](../companions/item-ledger-roles.md) and [item-ledger-driver](../companions/item-ledger-driver.md).

A node no longer applies an entry stamped more than twice the drift bound ahead of its clock. For two stores that is sight in one direction, and both served. The
one that sees now yields, by saying what a store with a full disk says. No new message and no new state of the machine.

Two things that reading did not show at first. The distance between two stamps is up to one drift bound less than that between the clocks, as the slower clock
is drawn along, so a threshold near the limit would leave a gap in which both serve. And with one *slow* clock the rule makes the slow store serve, which no other
node's caller finds fresh: without a second way to find it the rule would have traded two that serve for none that is found.

The review added where the rule does not reach: a look of 75 s or more, a clock set back without a restart, two drift bounds. And it keeps the distance of the stamps
apart from that of the clocks, up to five minutes more, which is the one that an operator reads.
