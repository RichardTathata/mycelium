## [2026-11-28] ingest | ER28: the Python adapters' write order, list cursor, Strands retry and read

Engineering review row ER28 (R5-01, R5-02, R21 Strands read, R21 checkpoint cursor). Each pinned by a test seen
failing first.

- **LangGraph's reference order, read.** The plan's §7 said LangGraph's ordering was not consulted. Read here from
  `langgraph-checkpoint` 4.3.2 (installed from the package's declared dependency, as CI installs it):
  `langgraph.checkpoint.base.writes_sort_key(task_path, task_id, idx)` is the order a super-step applies its writes
  in, and `InMemorySaver._ordered_writes` returns `pending_writes` sorted by it; `idx` is `WRITES_IDX_MAP.get(channel,
  idx)`, as this saver's key already has it. The saver sorted by `(task_id, idx)` and never read the `task_path` it
  stored. It now uses `writes_sort_key` (a local copy where an older 4.x lacks it), pinned against `InMemorySaver`
  itself in `tests/test_write_order_and_cursor.py`.
- **The list cursor.** The scan sorts the encoded keys `ckpt/{thread}/{ns}/{id}` descending; `before` compared the
  id alone, so a page ending in one namespace (or thread) skipped every newer checkpoint of the next. A `before`
  naming its thread is now compared as the encoded key it names. `InMemorySaver` has the id-only comparison too; the
  two agree where a namespace is given, which is what `get_state_history` passes. A `before` with no thread keeps
  the id comparison.
- **Strands.** A versioned write drew a fresh token per attempt, so a retry after a decided claim (a lost answer, a
  failed row write) found the claim holding another value and fenced its own writer; it now keeps the token per
  `(record, version)` until the write lands, as messages already did. A read (`read_agent`, `read_multi_agent`,
  `read_message`, `list_messages`) established the session's generation by consensus, a permanent claim that then
  refused `create_session` of that id for good; `_generation(..., establish=False)` on every read path looks it up
  and claims nothing. A view with no generation reads its rows as with claims off; writes still establish and are
  fenced from behind.

Pages: `dev/companions/companions.md`; the adapters' READMEs.
