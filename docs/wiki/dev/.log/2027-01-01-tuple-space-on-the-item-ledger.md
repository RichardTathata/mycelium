## [2027-01-01] ingest | the tuple space stands on the item ledger

- `mycelium-tuple-space` (`queues.rs`, `rpc.rs`, `http.rs`, `lib.rs`), `mycelium-effects`, both SDK clients. Page: [tuple-space](../companions/tuple-space.md).
- **A faster failover showed an older fault.** A client whose only peer was the old primary got its item from the new one and not the answer, and the item
  was away for its whole lease. With a takeover of 30 s the nodes had met by then. A node that was not heard from is now asked something harmless first.
- **A companion is often made before its node is started.** The driver would have looked at an empty view, found itself alone, and opened a link without the
  node's certificate. It waits for the node.
- **A clean stop was worse for an idle worker than a crash test shows.** The tests stopped a primary with callers that came back, and none with one that was parked. A
  rolling restart under work found it in 3 of 5 runs, and only a log of every request at both ends said where it was lost.
- **"Nobody had it here" is not "nobody had it".** Another store may have handed the item out while both served; the lease that came along says so.
- **A folder that is given is not a folder that is ours.** Closing it to others has to begin with what the log itself made.
- **What the log is bound to has to be known whenever it is opened.** The fleet is not, before the start.

## [2027-01-01] ingest | the blackboard stands on the item ledger

- `mycelium-blackboard` (`facts.rs`, `rpc.rs`, `http.rs`, `lib.rs`), `item_ledger::caller`, which the tuple space now uses too. Page: [blackboard](../companions/blackboard.md).
- **Without lanes little is left.** About 4,000 lines of store, log, sync, digest and election became 250 of facts.
- **Equal counts are not equal stores.** A test killed the primary when the mirror had as many facts; the last one posted was missing and the last one finished
  was still there.
