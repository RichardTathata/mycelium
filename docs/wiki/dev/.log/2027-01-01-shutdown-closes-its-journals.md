# 2027-01-01 — `shutdown()` closes every journal the node opened

Found through `examples/authority_drain.rs`, which restarts a store in one process. Enumerated by `grep 'Journal::open\|DurableEpochs::open'`
over `src/`, tests left out, and who closes each at a shutdown:

- the identity, client certificate, grant use, grant decision and call journals: closed by `shutdown_with_timeout` already;
- the audit history and head journals: with their own tasks;
- **not closed until the agent was dropped:** the evidence journal and the epochs of an `[authority]` table
  (`declared_authority::attach`), and a node's own knowledge heads (`own_heads.rs`). Closed now, with `Journal::close`.

`Journal::close` takes the handle's share in the file lock. Each message takes its share before it is handed over, so a close at the same
moment refuses it or waits for it. A kept handle answers `JournalError::Closed`.

**A journal that the application opened and attached is left alone:** whoever opens it closes it. It may be on another node too.
