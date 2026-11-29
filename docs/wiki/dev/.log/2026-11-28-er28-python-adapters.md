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
  naming its thread and namespace, where that (thread, namespace) is a group the listing covers, is now compared as
  the encoded key it names. Any other `before` — no namespace, another thread, or another namespace than the one
  listed — is compared by id, as `InMemorySaver` does. (As first written the key rule applied to any `before`
  naming a thread; review round 1 found it emptied a subgraph listing given `before={thread_id, checkpoint_id}`
  and misread a cursor from another thread.)
- **Strands.** A versioned write drew a fresh token per attempt, so a retry after a decided claim (a lost answer, a
  failed row write) found the claim holding another value and fenced its own writer; it now keeps the token per
  `(record, version)` until the write lands, as messages already did. A read (`read_agent`, `read_multi_agent`,
  `read_message`, `list_messages`) established the session's generation by consensus, a permanent claim that then
  refused `create_session` of that id for good; `_generation(..., establish=False)` on every read path looks it up
  and claims nothing. A view with no generation and no claim of the session reads its rows as with claims off; a
  view holding claims but not the session's claim raises `IncompleteSession` (review round 1: else a short read).
  Writes still establish and are fenced from behind.
- **Review round 1: a late retry.** Reusing the token per (record, version) let a late retry bury another writer's
  newer version: A's claim of v1 decided, its row lost; B serves v1 from A's pending copy and writes v2; A's retry
  is recognised by its token and wrote v1 over v2. Round 1 checked the row and the next claim on the writer's own
  view first; round 2 showed that view can lag, and A's row, the later clock, then won everywhere. **Decided
  (round 2): a recognised retry rewrites only its own pending copy** — the one its claim names — and writes neither
  the shared row nor the copy's removal. Readers serve it from the claim chain (`_read_versioned`, `read_message`
  and `list_messages` all go through `_from_claim`); the writer's next write moves the row on, fenced if B has
  claimed past it. The check was removed. The same rule now covers a message's held retry, whose row could bury a
  redaction another writer made of the message it served from the copy. A stray key under `claim/` makes reads of
  a never-created id raise `IncompleteSession` for good: detection, documented in the README.
- **Review round 3: pending copies.** Each retried version left its `pending/{token}` (up to ~1.5 MiB, gossiped and
  persisted) until `delete_session`. After an ordinary row write at version V, `_remove_superseded_pending` walks
  down from V-1 removing each earlier version's pending copy still present (the claim names its token), stopping
  at the first absent one; same lag window as any pending removal. Message copies are kept: a retried message's
  copy is the message — so its first-written text stays readable through the raw KV under `pending/` until
  `delete_session`, after a redaction too (pre-existing, stated in the README).

Pages: `dev/companions/companions.md`; the adapters' READMEs.
