## [2026-12-27] ingest | the driver of a companion's store

- `src/item_ledger/driver.rs`, `wire.rs`, `lease.rs`, `role/advert.rs`; used by no companion. Page:
  [item-ledger-driver](../companions/item-ledger-driver.md), new.
- **What has to happen at one moment belongs under one lock.** Leases and doors were first thought of as the companion's. Then a
  grant could fall between the reading of the leases and the shutting of the doors. In the store, a step sees all of it.
- **A block of a worker thread is not a hang of one task.** Tasks that wait in that thread's queue are stranded, and a peer got
  nothing at all from the node. A test now asks the driver to stop answering.
- **A test that passes at once may have tested the wrong moment.** A mirror took over and gave the role back within one step of the
  harness; the test looked after it.
- **A clean stop looked like a death.** The one that stopped knew its heir and did not say so, and nobody served for 16.5 s with a look
  of 10 s. It says so now, in its last message, and only to one that holds everything.
- **A rule about what a node sees is as good as what it has heard.** "One pass before it opens" held in every simulator. On real nodes
  a primary that came back had heard nobody in 6 of 8 starts: the node asks for the others' state up to 5 s after it starts, and the
  primary listened for 2 s. The first guess, a reply lost to a restarted peer, was wrong; the same test on that fix said so.
- **Two kinds of limits were counted in one unit.** With a shorter look the time a store may take to fill would have shrunk with it.
  What counts missed advertisements stays in looks, what is a time is in milliseconds.
- **A store under a harness that is still working is not comparable.** The first stall runs reported a few lost items, also where
  nothing had happened. With the caller halted before the count there was none.
