## [2026-12-23] ingest | the lock-order table and the wiki's identifiers gated

**What:** the mechanical part of two sweeps that `/wiki-lint` did by hand is now a `make check` and CI gate; the rest
stays with the skill (*Not gated*, below). `scripts/check-lock-order.py` diffs the
[lock-order table](../concurrency/lock-order.md) against the library crates both ways; `scripts/check-identifiers.py`
checks that every code name of the shapes it reads, cited in backticks on a wiki page (outside `.log/` and the
delivery ledger), occurs in the code, in report mode over a baseline of today's misses. Pages touched:
`concurrency/lock-order.md` (its gate paragraph, and six rows that now name a second holder of their lock).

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
  found there proves nothing. Of the 26 baselined misses, 18 name on purpose something that is not this repository's
  code, each with its reason (clippy and rustc lints, papaya, stateright and serde_json APIs, a Linux flag, product
  names, names a page cites as never built or removed); the other 8 are drift, each to be fixed on its page and its
  line deleted. `dev/history.md` is exempt with `.log/`: a dated entry names the code as it stood that day.
- **A row must still name a lock.** A lock replaced by an atomic or a lock-free map leaves a row naming a field that
  exists, so "the field exists" is not enough: a row passes only if it names a lock, and a named field that is not a
  lock must hold a type whose lock the row names (`CoreCtx::soft_state_holders` holds a `Registrations`).
- **A field's `#[cfg(test)]` is not an item's.** Read as an item attribute, its span runs to the next brace — the next
  struct or `impl` — and hides that item's locks.
- **A crate name can also be a module name.** `http` is the `http` crate and `src/agent/http/`; an `http::` path is
  checked, not skipped as external.
- **Not gated:** the flat-acquisition invariant itself; a lock created in a local, in an enum variant, under a renamed
  import, or in a struct sharing its name with one in another crate; a bare `snake_case` name with one underscore (most
  function names, about 1,350 spans, a few of them drift); the watch-channel read-modify-write sweep and the
  closed-set enumeration check — those stay with `/wiki-lint` and review.
