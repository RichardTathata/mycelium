## [2026-12-23] ingest | the lock-order table and the wiki's identifiers gated

**What:** two sweeps that `/wiki-lint` did by hand are now `make check` and CI gates. `scripts/check-lock-order.py`
diffs the [lock-order table](../concurrency/lock-order.md) against the library crates both ways;
`scripts/check-identifiers.py` checks that every code name a wiki page cites in backticks (outside `.log/`) occurs in
the code, in report mode over a baseline of today's misses. Pages touched: `concurrency/lock-order.md` (its gate
paragraph, and six rows that now name a second holder of their lock).

**Durable knowledge:**
- **A lock's `Arc` held by a second struct is a second declaration.** The first run found six: `GcContext::signal_boundary`
  (row 4), `InstallTaskGuard::hosted` and `::loading` (rows 21, 22), `Served::log` (row 50),
  `BlobInstalled::placements` (row 84), and `Registrations::inner` behind row 83's two fields. None was a new lock, so
  each row names its holder ("shared with") rather than gaining a row.
- **A field typed by a lock alias is a lock field.** `TaskCtx::rpc_pending` (`RpcPending`), `SignalLog::sender_log`
  (`SenderLog`) and the invocation log (`InvocationLog`) carry no `Mutex<` in their own text; the gate resolves lock
  aliases, through an alias of an alias too.
- **Test code is outside the claim, but a row may name it.** About thirty test fixtures hold a lock; rows 57 and 80 name
  two test-only statics on purpose.
- **The identifier sweep's tree must not include the mutation suites**: a suite plants the missing name, so a name
  found there proves nothing. Of the 34 baselined misses, 12 are third-party names (clippy lints, papaya, wasmtime,
  stateright, serde_json, a Linux flag); the other 22 are candidates for drift, each to be fixed on its page and its
  line deleted.
- **Not gated:** the flat-acquisition invariant itself, a lock created in a local, the watch-channel
  read-modify-write sweep and the closed-set enumeration check — those stay with `/wiki-lint` and review.
