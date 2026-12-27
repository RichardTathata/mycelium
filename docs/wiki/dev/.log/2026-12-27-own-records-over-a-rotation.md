## [2026-12-27] ingest | which of its own records a node reads under a key it has replaced

- A rotation retires the old key, and what counts now is refused under it. Two kinds of record a node wrote itself are still read under it,
  if made up to the retirement (`gateway_caller::signed_by_node_once`): a door's uses and releases, and an issued grant on the revoke
  route. A stolen key never counts.
- **The time is the record's own word**, so whoever kept a copy of a retired key can date a record back. That is why the list is two long, and
  each has its reason: a use is a use, a release the door's memory lacks reads as replayed, and a grant is read there only to be ended.
- It was longer for a day. Under a retired key a forged checkpoint hid a call's cancel, a forged window made the collector forget a live call, and a
  grant's checkpoint blocked its issue. "Only the node's own bookkeeping reads it" was the reason given and is none: that
  bookkeeping decides what the node tells others.
- What a gateway holds in memory wins over a record: `collect` ends no call by its window, and signs both records again under the new key.
