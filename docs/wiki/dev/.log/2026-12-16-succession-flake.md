## [2026-12-16] ingest | an own record written, then registered, is republished stale in between

Intermittent failure of `succession_tests::after_narrowing_a_node_without_a_judged_successor_record_has_no_trusted_key`
at its own-key assertion (once in a full `--features tls,test-frame-filter` run; 5 of 5 alone). Root cause in product
code: `GossipAgent::change_roots` wrote the certificate it now presents to `sys/identity-cert/{self}/{key}` — the
**same path** as the old certificate, the key unchanged — and only then registered it in `own_records`. The identity
watcher, woken by the write, ran `republish_own` in between, saw the store's new bytes differ from the old registration
and wrote the old CA1 certificate back (with a newer stamp, so fleet-wide); the re-fold judged it under the narrowed
roots, dropped it, and the node's own key had no anchor until the watcher's next pass restored the record. Reordering
alone would not close it: a republish that read the old registration just before both steps still writes it after.
Fix: `IdentityLedger::own_lock` orders every own-record write (`IdentityLedger::publish_own`) and registration against
`republish_own`'s whole compare-and-write. The original assertion did not fail in 90 runs of the module under six
parallel processes; the mechanism did, every time: `a_change_of_roots_publishes_its_record_in_one_step_against_republish`
(a thread running `republish_own` without pause through 21 changes of roots) counted 42 stale rewrites on the unfixed
code in each of 3 runs, 0 after. The pattern to look for: a write and the registration that a republish or
reconcile loop compares against, done as two steps at a path that keeps its name when its value changes.
Updated: [lock-order](../concurrency/lock-order.md) (row 88; row 82 names it).
